//! Synchronous KS property transport. No playback endpoint, shared pointers or files.
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::mem::size_of;
use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
use std::ptr::{null, null_mut};

use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Media::KernelStreaming::{
    IOCTL_KS_PROPERTY, KSCATEGORY_TOPOLOGY, KSPROPERTY_TYPE_GET,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

pub const NAME: &str = "Sonvirel Virtual Microphone";
pub const SELECTOR: &str = "sonvirel";
pub(crate) const BATCH: usize = 480;
const VERSION: u32 = 0x53560001;
const PROPERTY_SET: GUID = GUID::from_u128(0x02f213cc_ecc1_4dee_954a_5c27d55af782);

#[repr(u32)]
#[derive(Clone, Copy)]
enum Command {
    Probe,
    Push,
    Flush,
    Close,
    Acquire,
}

// KSPROPERTY followed by sv::Packet (driver/fifo.h). No padding or pointers.
#[repr(C)]
struct Request {
    set: GUID,
    id: u32,
    flags: u32,
    version: u32,
    command: Command,
    target: u32,
    frames: u32,
    samples: [i32; BATCH],
}

#[repr(C)]
#[derive(Default, Debug, Copy, Clone)]
pub(crate) struct Status {
    version: u32,
    pub running: u32,
    pub queued: u32,
    pub underruns: u32,
    pub dropped: u32,
    pub primed: u32,
}

const _: () = assert!(size_of::<Request>() == 24 + 1936 && size_of::<Status>() == 24);

fn topology_path() -> Result<OsString> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    for _ in 0..3 {
        let mut size = 0;
        // SAFETY: CM returns the MULTI_SZ size in UTF-16 code units.
        let result = unsafe {
            CM_Get_Device_Interface_List_SizeW(&mut size, &KSCATEGORY_TOPOLOGY, null(), flags)
        };
        ensure!(
            result == CR_SUCCESS,
            "CM_Get_Device_Interface_List_SizeW: {result}"
        );
        let mut paths = vec![0u16; size as usize];
        // SAFETY: the buffer contains exactly size writable u16 elements.
        let result = unsafe {
            CM_Get_Device_Interface_ListW(
                &KSCATEGORY_TOPOLOGY,
                null(),
                paths.as_mut_ptr(),
                size,
                flags,
            )
        };
        if result == CR_BUFFER_SMALL {
            continue;
        }
        ensure!(
            result == CR_SUCCESS,
            "CM_Get_Device_Interface_ListW: {result}"
        );
        for path in paths.split(|&v| v == 0) {
            let name = OsString::from_wide(path);
            if name
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(r"\sonvireltopology")
            {
                return Ok(name);
            }
        }
        bail!(
            "Драйвер {NAME} не найден. Установите подписанный пакет SonvirelMic и обновите устройства."
        );
    }
    bail!("Список устройств меняется. Обновите устройства.")
}

pub fn is_microphone(name: &str) -> bool {
    name.to_ascii_lowercase().contains("sonvirel")
}

pub fn probe() -> Result<()> {
    Connection::open()?.exchange(Command::Probe, &[], 0)?;
    Ok(())
}

pub(crate) struct Connection {
    file: File,
    owned: bool,
}

impl Connection {
    fn open() -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(topology_path()?)
            .context("Не удалось открыть интерфейс SonvirelMic")?;
        Ok(Self { file, owned: false })
    }

    pub fn acquire() -> Result<Self> {
        let mut conn = Self::open()?;
        conn.exchange(Command::Acquire, &[], 0)
            .context("Виртуальный микрофон занят или недоступен")?;
        conn.owned = true;
        Ok(conn)
    }

    pub fn push(&self, samples: &[f32], target: u32) -> Result<Status> {
        ensure!(!samples.is_empty() && samples.len() <= BATCH);
        self.exchange(Command::Push, samples, target)
    }

    pub fn flush(&self) -> Result<()> {
        self.exchange(Command::Flush, &[], 0)?;
        Ok(())
    }

    fn exchange(&self, command: Command, samples: &[f32], target: u32) -> Result<Status> {
        let mut request = Request {
            set: PROPERTY_SET,
            id: 1,
            flags: KSPROPERTY_TYPE_GET,
            version: VERSION,
            command,
            target,
            frames: samples.len() as u32,
            samples: [0; BATCH],
        };
        for (dst, &x) in request.samples.iter_mut().zip(samples) {
            *dst = pcm32(x);
        }
        let mut reply = Status::default();
        let mut written = 0;
        // SAFETY: synchronous handle, distinct fixed-size live buffers. All
        // reply bit patterns are valid; verify protocol version before use.
        let ok = unsafe {
            DeviceIoControl(
                self.file.as_raw_handle(),
                IOCTL_KS_PROPERTY,
                (&raw const request).cast(),
                size_of::<Request>() as u32,
                (&raw mut reply).cast(),
                size_of::<Status>() as u32,
                &mut written,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context("SonvirelMic: ошибка обмена с драйвером");
        }
        ensure!(
            written as usize == size_of::<Status>()
                && reply.version == VERSION
                && reply.queued <= 4096
                && reply.running <= 1
                && reply.primed <= 1,
            "Несовместимая версия SonvirelMic"
        );
        Ok(reply)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.owned {
            let _ = self.exchange(Command::Close, &[], 0);
        }
    }
}

fn pcm32(x: f32) -> i32 {
    if x.is_finite() {
        (x * 2147483648.0).round() as i32
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm32_preserves_voice_range_and_saturates() {
        for x in [-1.0, -0.003, 0.0, 0.125, 0.875, 1.0] {
            assert_eq!(pcm32(x) as f32 / 2147483648.0, x);
        }
        assert_eq!(pcm32(f32::NAN), 0);
        assert_eq!(pcm32(1.2), i32::MAX);
        assert_eq!(pcm32(-1.2), i32::MIN);
    }

    #[test]
    #[ignore = "requires a signed SonvirelMic and exclusive test use of the virtual input"]
    fn signed_driver_delivers_pcm_then_silence() -> Result<()> {
        use crate::audio::{
            com::ComGuard,
            endpoint::{self, Flow},
            stream::{CaptureStream, StreamTuning},
            wave::{ChannelMode, Level},
        };
        use std::time::{Duration, Instant};

        let _com = ComGuard::init_mta()?;
        let mic = Connection::acquire()?;
        let device = endpoint::resolve(Flow::Capture, NAME)?;
        ensure!(is_microphone(&device.name));
        let mut reader = CaptureStream::open(&device.id, StreamTuning { period_ms: Some(2) })?;
        let mut data = Vec::with_capacity(4096);
        let mut block = [0.0; BATCH];
        for (i, x) in block.iter_mut().enumerate() {
            *x = 0.05 * (std::f32::consts::TAU * i as f32 / 48.0).sin();
        }
        let start = Instant::now();
        let mut heard = false;
        let mut flushed = false;
        let mut quiet = 0;
        while start.elapsed() < Duration::from_secs(2) {
            ensure!(reader.wait(500)?, "No WaveRT packet");
            data.clear();
            reader.read_into(&mut data, ChannelMode::Mix, &mut Level::default())?;
            if data.is_empty() {
                continue;
            }
            if start.elapsed() < Duration::from_secs(1) {
                heard |= data.iter().any(|v| v.abs() > 0.001);
                for chunk in data.chunks(BATCH) {
                    let reply = mic.push(&block[..chunk.len()], 240)?;
                    ensure!(reply.running == 1, "WaveRT stream not running");
                }
            } else if !flushed {
                mic.flush()?;
                flushed = true;
            } else if start.elapsed() > Duration::from_millis(1300) {
                ensure!(
                    data.iter().all(|v| v.abs() < 0.0001),
                    "Stale audio after flush"
                );
                quiet += data.len();
            }
        }
        ensure!(
            heard && quiet >= 4800,
            "No test signal or too few silent frames"
        );
        Ok(())
    }
}
