use std::ptr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioCaptureClient, IAudioClient, IAudioClient3,
    IAudioRenderClient,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{HSTRING, Interface};

use super::endpoint::{device_by_id, mix_format};
use super::wave::{ChannelMode, Level, WaveFormat};

#[derive(Clone, Copy, Debug, Default)]
pub struct StreamTuning {
    /// Requested engine period. `None` lets WASAPI choose its default.
    pub period_ms: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub format: WaveFormat,
    pub buffer_frames: u32,
    pub period_frames: u32,
    pub default_period_ms: f32,
    pub min_period_ms: f32,
    pub endpoint_latency_ms: f32,
    pub low_latency: bool,
}

impl StreamInfo {
    pub fn period_ms(&self) -> f32 {
        self.period_frames as f32 * 1000.0 / self.format.sample_rate as f32
    }

    pub fn buffer_ms(&self) -> f32 {
        self.buffer_frames as f32 * 1000.0 / self.format.sample_rate as f32
    }
}

pub struct SharedEvent {
    handle: HANDLE,
}

// HANDLE is a plain kernel object handle. The event is safe to set/wait from several
// threads; ownership stays with this wrapper.
unsafe impl Send for SharedEvent {}
unsafe impl Sync for SharedEvent {}

impl SharedEvent {
    pub fn new() -> Result<Arc<Self>> {
        let handle = unsafe { CreateEventW(None, false, false, None) }
            .context("не удалось создать событие WASAPI")?;
        Ok(Arc::new(Self { handle }))
    }

    pub fn set(&self) {
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.handle);
        }
    }

    pub fn wait(&self, timeout_ms: u32) -> Result<bool> {
        match unsafe { WaitForSingleObject(self.handle, timeout_ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(windows::core::Error::from_thread().into()),
            other => bail!("неожиданный результат WaitForSingleObject: {}", other.0),
        }
    }
}

impl Drop for SharedEvent {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// RAII guard for an audio thread registered with the Windows multimedia scheduler.
pub struct MmcssTask {
    handle: Option<HANDLE>,
}

impl MmcssTask {
    pub fn enable(name: &str) -> Self {
        let mut index = 0u32;
        let handle =
            unsafe { AvSetMmThreadCharacteristicsW(&HSTRING::from(name), &mut index).ok() };
        Self { handle }
    }
}

impl Drop for MmcssTask {
    fn drop(&mut self) {
        if let Some(handle) = self.handle {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
    }
}

struct EventHandle(HANDLE);

impl Drop for EventHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn initialize_client(
    device_id: &str,
    tuning: StreamTuning,
) -> Result<(IAudioClient, WaveFormat, StreamInfo)> {
    let device = device_by_id(device_id)?;
    let format = mix_format(&device)?;

    let mut default_period_100ns = 0i64;
    let mut min_period_100ns = 0i64;

    // Preferred path: IAudioClient3 lets us request the smallest period the driver
    // actually supports instead of assuming every engine runs at 10 ms.
    let client3 = unsafe { device.Activate::<IAudioClient3>(CLSCTX_ALL, None) }.ok();
    if let Some(ref c3) = client3 {
        let base: IAudioClient = c3
            .cast()
            .context("IAudioClient3 не приводится к IAudioClient")?;
        let _ = unsafe {
            base.GetDevicePeriod(Some(&mut default_period_100ns), Some(&mut min_period_100ns))
        };

        let mut default_frames = 0u32;
        let mut fundamental = 0u32;
        let mut min_frames = 0u32;
        let mut max_frames = 0u32;
        let period_query = unsafe {
            c3.GetSharedModeEnginePeriod(
                format.as_ptr(),
                &mut default_frames,
                &mut fundamental,
                &mut min_frames,
                &mut max_frames,
            )
        };

        if let (true, Some(ms)) = (period_query.is_ok(), tuning.period_ms) {
            let requested = (ms as u64 * format.sample_rate as u64 / 1000) as u32;
            let quantum = fundamental.max(1);
            let rounded = requested
                .saturating_add(quantum / 2)
                .saturating_div(quantum)
                .max(1)
                .saturating_mul(quantum);
            let chosen = rounded.clamp(min_frames.max(quantum), max_frames.max(min_frames));

            if unsafe {
                c3.InitializeSharedAudioStream(
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    chosen,
                    format.as_ptr(),
                    None,
                )
            }
            .is_ok()
            {
                let buffer_frames = unsafe { base.GetBufferSize() }
                    .context("не удалось получить размер буфера (IAudioClient3)")?;
                let endpoint_latency = unsafe { base.GetStreamLatency() }.unwrap_or(0);
                let info = StreamInfo {
                    format: format.clone(),
                    buffer_frames,
                    period_frames: chosen,
                    default_period_ms: default_frames as f32 * 1000.0 / format.sample_rate as f32,
                    min_period_ms: min_frames as f32 * 1000.0 / format.sample_rate as f32,
                    endpoint_latency_ms: endpoint_latency as f32 / 10_000.0,
                    low_latency: true,
                };
                return Ok((base, format, info));
            }
        }
    }

    // Fallback: classic shared-mode event-driven stream at the engine default period.
    let client: IAudioClient = unsafe {
        device
            .Activate(CLSCTX_ALL, None)
            .context("не удалось активировать IAudioClient")?
    };
    let _ = unsafe {
        client.GetDevicePeriod(Some(&mut default_period_100ns), Some(&mut min_period_100ns))
    };

    let mut hns_buffer = 0i64;
    if let Some(ms) = tuning.period_ms {
        // Two engine periods leave the renderer one period of slack while keeping
        // latency bounded. WASAPI rounds this up to a supported period.
        hns_buffer = ms as i64 * 2 * 10_000;
    }

    let init = |buffer_duration: i64| unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            buffer_duration,
            0,
            format.as_ptr(),
            None,
        )
    };

    if let Err(error) = init(hns_buffer) {
        if hns_buffer != 0 {
            init(0).with_context(|| {
                format!(
                    "не удалось открыть поток (период {} мс): {error}",
                    tuning.period_ms.unwrap_or(0)
                )
            })?;
        } else {
            return Err(error).context("не удалось открыть общий поток WASAPI");
        }
    }

    let buffer_frames =
        unsafe { client.GetBufferSize() }.context("не удалось получить размер буфера")?;
    let endpoint_latency = unsafe { client.GetStreamLatency() }.unwrap_or(0);
    let default_period_ms = default_period_100ns as f32 / 10_000.0;
    let min_period_ms = min_period_100ns as f32 / 10_000.0;
    let period_frames = if default_period_ms > 0.0 {
        (default_period_ms * format.sample_rate as f32 / 1000.0).round() as u32
    } else {
        buffer_frames / 2
    };

    let info = StreamInfo {
        format: format.clone(),
        buffer_frames,
        period_frames: period_frames.max(1),
        default_period_ms,
        min_period_ms,
        endpoint_latency_ms: endpoint_latency as f32 / 10_000.0,
        low_latency: false,
    };
    Ok((client, format, info))
}

pub struct CaptureStream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    _event: EventHandle,
    /// WASAPI marks the first packet of a fresh stream as discontinuous even
    /// though nothing went wrong, so it must not be reported as a glitch.
    first_packet: bool,
    pub info: StreamInfo,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CaptureRead {
    pub frames: u32,
    pub qpc_position: u64,
    pub silent_packets: u32,
    pub discontinuities: u32,
}

impl CaptureStream {
    pub fn open(device_id: &str, tuning: StreamTuning) -> Result<Self> {
        let (client, format, info) = initialize_client(device_id, tuning)?;
        let event = unsafe { CreateEventW(None, false, false, None) }
            .context("не удалось создать событие захвата")?;
        unsafe { client.SetEventHandle(event) }.context("не удалось привязать событие захвата")?;
        let capture: IAudioCaptureClient =
            unsafe { client.GetService() }.context("не удалось получить IAudioCaptureClient")?;
        unsafe { client.Start() }.context("не удалось запустить захват")?;

        Ok(Self {
            client,
            capture,
            _event: EventHandle(event),
            first_packet: true,
            info: StreamInfo { format, ..info },
        })
    }

    pub fn wait(&self, timeout_ms: u32) -> Result<bool> {
        match unsafe { WaitForSingleObject(self._event.0, timeout_ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(windows::core::Error::from_thread().into()),
            other => bail!("неожиданный результат WaitForSingleObject: {}", other.0),
        }
    }

    pub fn read_into(
        &mut self,
        out: &mut Vec<f32>,
        mode: ChannelMode,
        level: &mut Level,
    ) -> Result<CaptureRead> {
        let mut result = CaptureRead::default();
        let block_align = self.info.format.bytes_per_frame();

        for _ in 0..256 {
            let packet_frames = unsafe { self.capture.GetNextPacketSize() }
                .context("не удалось получить размер пакета захвата")?;
            if packet_frames == 0 {
                break;
            }

            let mut data: *mut u8 = ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut qpc = 0u64;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
            }
            .context("не удалось прочитать пакет захвата")?;

            let mut conversion: Result<()> = Ok(());
            if frames > 0 {
                result.frames += frames;
                result.qpc_position = qpc;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    result.silent_packets += 1;
                    out.resize(out.len() + frames as usize, 0.0);
                } else {
                    let len = frames as usize * block_align;
                    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                    conversion =
                        self.info
                            .format
                            .append_mono(bytes, frames as usize, mode, out, level);
                }
                if !self.first_packet
                    && flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0
                {
                    result.discontinuities += 1;
                }
                self.first_packet = false;
            }

            unsafe { self.capture.ReleaseBuffer(frames) }
                .context("не удалось вернуть пакет захвата")?;
            conversion?;
        }
        Ok(result)
    }

    /// Read packets as interleaved device-format bytes for analysis.
    ///
    /// Unlike `read_into`, this keeps every channel and does not convert or
    /// downmix. Used by the `probe` command outside the real-time path.
    pub fn read_raw_into(&mut self, out: &mut Vec<u8>) -> Result<CaptureRead> {
        let mut result = CaptureRead::default();
        let block_align = self.info.format.bytes_per_frame();

        for _ in 0..256 {
            let packet_frames = unsafe { self.capture.GetNextPacketSize() }
                .context("не удалось получить размер пакета захвата")?;
            if packet_frames == 0 {
                break;
            }

            let mut data: *mut u8 = ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut qpc = 0u64;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
            }
            .context("не удалось прочитать пакет захвата")?;

            if frames > 0 {
                result.frames += frames;
                result.qpc_position = qpc;
                let len = frames as usize * block_align;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    result.silent_packets += 1;
                    out.resize(out.len() + len, 0);
                } else {
                    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
                    out.extend_from_slice(bytes);
                }
                if !self.first_packet
                    && flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0
                {
                    result.discontinuities += 1;
                }
                self.first_packet = false;
            }

            unsafe { self.capture.ReleaseBuffer(frames) }
                .context("не удалось вернуть пакет захвата")?;
        }
        Ok(result)
    }
}

impl Drop for CaptureStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

pub struct RenderStream {
    client: IAudioClient,
    render: IAudioRenderClient,
    _event: EventHandle,
    pub info: StreamInfo,
}

impl RenderStream {
    pub fn open(device_id: &str, tuning: StreamTuning) -> Result<Self> {
        let (client, format, info) = initialize_client(device_id, tuning)?;
        let event = unsafe { CreateEventW(None, false, false, None) }
            .context("не удалось создать событие вывода")?;
        unsafe { client.SetEventHandle(event) }.context("не удалось привязать событие вывода")?;
        let render: IAudioRenderClient =
            unsafe { client.GetService() }.context("не удалось получить IAudioRenderClient")?;
        unsafe { client.Start() }.context("не удалось запустить вывод")?;

        Ok(Self {
            client,
            render,
            _event: EventHandle(event),
            info: StreamInfo { format, ..info },
        })
    }

    pub fn wait(&self, timeout_ms: u32) -> Result<bool> {
        match unsafe { WaitForSingleObject(self._event.0, timeout_ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(windows::core::Error::from_thread().into()),
            other => bail!("неожиданный результат WaitForSingleObject: {}", other.0),
        }
    }

    pub fn available_frames(&mut self) -> Result<u32> {
        let padding = unsafe { self.client.GetCurrentPadding() }
            .context("не удалось получить заполнение буфера вывода")?;
        Ok(self.info.buffer_frames.saturating_sub(padding))
    }

    /// Frames consumed by the device in one engine period.
    pub fn period_frames(&self) -> u32 {
        self.info.period_frames.max(1)
    }

    pub fn write<F>(&mut self, frames: u32, fill: F) -> Result<()>
    where
        F: FnOnce(&mut [u8]),
    {
        if frames == 0 {
            return Ok(());
        }
        let ptr =
            unsafe { self.render.GetBuffer(frames) }.context("не удалось получить буфер вывода")?;
        let len = frames as usize * self.info.format.bytes_per_frame();
        {
            let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
            fill(dst);
        }
        unsafe { self.render.ReleaseBuffer(frames, 0) }
            .context("не удалось вернуть буфер вывода")?;
        Ok(())
    }

    pub fn write_silence(&mut self, frames: u32) -> Result<()> {
        self.write(frames, |dst| dst.fill(0))
    }
}

impl Drop for RenderStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
