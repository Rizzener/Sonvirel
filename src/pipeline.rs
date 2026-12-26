use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use rtrb::{Consumer, Producer, RingBuffer};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

use crate::audio::com::ComGuard;
use crate::audio::endpoint::DeviceInfo;
use crate::audio::stream::{CaptureStream, MmcssTask, RenderStream, SharedEvent, StreamTuning};
use crate::audio::wave::{ChannelMode, INTERNAL_RATE, Level, dbfs};
use crate::dsp::{Mode, Parameters, Processor, Voice};
use crate::resample::{CaptureRateAdapter, StreamingResampler};

use crate::audio::{
    endpoint::{self, Flow},
    virtual_mic,
};

mod latency;
mod native;

#[derive(Clone, Debug)]
pub enum Output {
    VirtualMic,
    Wasapi(DeviceInfo),
}

impl Output {
    pub fn resolve(selector: &str, force: bool) -> Result<Self> {
        let selector = selector.trim();
        if selector.eq_ignore_ascii_case(virtual_mic::SELECTOR)
            || selector.eq_ignore_ascii_case(virtual_mic::NAME)
        {
            return Ok(Self::VirtualMic);
        }
        let device = endpoint::resolve(Flow::Render, selector)?;
        if !force && !endpoint::is_virtual_cable_output(&device.name) {
            bail!(
                "Вывод на «{}» может вызвать обратную связь. Выберите Sonvirel Virtual Microphone или явно разрешите небезопасный маршрут.",
                device.name
            )
        }
        Ok(Self::Wasapi(device))
    }

    pub fn display(&self) -> String {
        match self {
            Self::VirtualMic => virtual_mic::NAME.to_string(),
            Self::Wasapi(device) => device.display(),
        }
    }
}

enum Sink {
    VirtualMic(Box<native::NativeOutput>),
    Wasapi(Producer<f32>),
}
use latency::QueueController;

const RING_CAPACITY: usize = 32_768;
const PROCESS_CHUNK: usize = 480;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub kind: EventKind,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct RunConfig {
    pub input: DeviceInfo,
    pub output: Output,
    pub mode: Mode,
    pub params: Parameters,
    pub channel_mode: ChannelMode,
    pub target_ms: f32,
    pub period_ms: Option<u32>,
    pub stats_interval: Duration,
    pub hotkeys: bool,
    pub duration: Option<Duration>,
}

pub struct Control {
    pending_voice: Mutex<Option<Voice>>,
    stop: AtomicBool,
    muted: AtomicBool,
    pause_capture: AtomicBool,
    flush_epoch: AtomicU64,
    flush_requested: AtomicBool,
    requested_target_ms: AtomicU32,
    effective_target_ms: AtomicU32,
}

impl Control {
    fn new(target_ms: f32) -> Self {
        Self {
            pending_voice: Mutex::new(None),
            stop: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            pause_capture: AtomicBool::new(false),
            flush_epoch: AtomicU64::new(1),
            flush_requested: AtomicBool::new(false),
            requested_target_ms: AtomicU32::new(target_ms.max(1.0).to_bits()),
            effective_target_ms: AtomicU32::new(target_ms.max(1.0).to_bits()),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub fn set_voice(&self, voice: Voice) -> Result<()> {
        voice.validate()?;
        *self
            .pending_voice
            .lock()
            .map_err(|_| anyhow::anyhow!("Настройки голоса недоступны"))? = Some(voice);
        Ok(())
    }

    pub fn toggle_mute(&self) -> bool {
        !self.muted.fetch_xor(true, Ordering::AcqRel)
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    pub fn toggle_pause_capture(&self) -> bool {
        !self.pause_capture.fetch_xor(true, Ordering::AcqRel)
    }

    pub fn is_capture_paused(&self) -> bool {
        self.pause_capture.load(Ordering::Acquire)
    }

    pub fn set_capture_paused(&self, paused: bool) {
        self.pause_capture.store(paused, Ordering::Release);
    }

    pub fn bump_flush_epoch(&self) {
        self.flush_epoch.fetch_add(1, Ordering::AcqRel);
    }

    fn flush_epoch(&self) -> u64 {
        self.flush_epoch.load(Ordering::Acquire)
    }

    pub fn request_flush(&self) {
        self.flush_requested.store(true, Ordering::Release);
    }

    fn take_flush_request(&self) -> bool {
        self.flush_requested.swap(false, Ordering::AcqRel)
    }

    pub fn requested_target_ms(&self) -> f32 {
        f32::from_bits(self.requested_target_ms.load(Ordering::Relaxed))
    }

    fn set_effective_target_ms(&self, value: f32) {
        self.effective_target_ms
            .store(value.to_bits(), Ordering::Relaxed);
    }

    pub fn effective_target_ms(&self) -> f32 {
        f32::from_bits(self.effective_target_ms.load(Ordering::Relaxed))
    }
}

pub struct Stats {
    capture_period_ms: AtomicU32,
    pub capture_online: AtomicBool,
    pub render_online: AtomicBool,
    pub input_rms_db: AtomicU32,
    pub input_peak_db: AtomicU32,
    pub output_rms_db: AtomicU32,
    pub output_peak_db: AtomicU32,
    pub queue_ms: AtomicU32,
    pub target_ms: AtomicU32,
    pub ratio_ppm: AtomicI32,
    pub proc_p50_us: AtomicU32,
    pub proc_p99_us: AtomicU32,
    pub proc_max_us: AtomicU32,
    pub captured_frames: AtomicU64,
    pub processed_frames: AtomicU64,
    pub rendered_frames: AtomicU64,
    pub dropped_capture: AtomicU64,
    pub dropped_output: AtomicU64,
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub discontinuities: AtomicU64,
    pub capture_restarts: AtomicU64,
    pub render_restarts: AtomicU64,
    pub flushes: AtomicU64,
    capture_desc: Mutex<String>,
    render_desc: Mutex<String>,
}

impl Stats {
    fn new() -> Self {
        Self {
            capture_period_ms: AtomicU32::new(0),
            capture_online: AtomicBool::new(false),
            render_online: AtomicBool::new(false),
            input_rms_db: AtomicU32::new((-120.0f32).to_bits()),
            input_peak_db: AtomicU32::new((-120.0f32).to_bits()),
            output_rms_db: AtomicU32::new((-120.0f32).to_bits()),
            output_peak_db: AtomicU32::new((-120.0f32).to_bits()),
            queue_ms: AtomicU32::new(0.0f32.to_bits()),
            target_ms: AtomicU32::new(0.0f32.to_bits()),
            ratio_ppm: AtomicI32::new(0),
            proc_p50_us: AtomicU32::new(0),
            proc_p99_us: AtomicU32::new(0),
            proc_max_us: AtomicU32::new(0),
            captured_frames: AtomicU64::new(0),
            processed_frames: AtomicU64::new(0),
            rendered_frames: AtomicU64::new(0),
            dropped_capture: AtomicU64::new(0),
            dropped_output: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            discontinuities: AtomicU64::new(0),
            capture_restarts: AtomicU64::new(0),
            render_restarts: AtomicU64::new(0),
            flushes: AtomicU64::new(0),
            capture_desc: Mutex::new("не открыт".to_string()),
            render_desc: Mutex::new("не открыт".to_string()),
        }
    }

    fn set_capture_desc(&self, text: String) {
        if let Ok(mut desc) = self.capture_desc.lock() {
            *desc = text;
        }
    }

    fn set_render_desc(&self, text: String) {
        if let Ok(mut desc) = self.render_desc.lock() {
            *desc = text;
        }
    }

    pub fn capture_desc(&self) -> String {
        self.capture_desc
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "неизвестно".to_string())
    }

    pub fn render_desc(&self) -> String {
        self.render_desc
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "неизвестно".to_string())
    }

    fn publish_input(&self, level: Level) {
        self.input_rms_db
            .store(dbfs(level.rms).to_bits(), Ordering::Relaxed);
        self.input_peak_db
            .store(dbfs(level.peak).to_bits(), Ordering::Relaxed);
    }

    /// The input level must not show the last packet while the endpoint is gone.
    fn clear_input_level(&self) {
        let silence = (-120.0f32).to_bits();
        self.input_rms_db.store(silence, Ordering::Relaxed);
        self.input_peak_db.store(silence, Ordering::Relaxed);
    }

    fn publish_output(&self, level: Level) {
        self.output_rms_db
            .store(dbfs(level.rms).to_bits(), Ordering::Relaxed);
        self.output_peak_db
            .store(dbfs(level.peak).to_bits(), Ordering::Relaxed);
    }
}

pub(crate) fn send_event(tx: &Sender<Event>, kind: EventKind, text: impl Into<String>) {
    let event = Event {
        kind,
        text: text.into(),
    };
    match tx.try_send(event) {
        Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
    }
}

fn sleep_interruptible(control: &Control, duration: Duration) {
    let started = Instant::now();
    while started.elapsed() < duration {
        if control.is_stopped() {
            break;
        }
        thread::sleep(Duration::from_millis(50).min(duration));
    }
}

fn drain_ring<T>(consumer: &mut Consumer<T>) {
    while consumer.pop().is_ok() {}
}

struct CaptureThreadArgs {
    device: DeviceInfo,
    tuning: StreamTuning,
    channel_mode: ChannelMode,
    control: Arc<Control>,
    stats: Arc<Stats>,
    events: Sender<Event>,
    wake: Arc<SharedEvent>,
    producer: Producer<f32>,
}

fn capture_thread(args: CaptureThreadArgs) {
    let CaptureThreadArgs {
        device,
        tuning,
        channel_mode,
        control,
        stats,
        events,
        wake,
        mut producer,
    } = args;

    let _com = match ComGuard::init_mta() {
        Ok(guard) => guard,
        Err(error) => {
            send_event(
                &events,
                EventKind::Error,
                format!("COM в потоке захвата: {error:#}"),
            );
            return;
        }
    };
    let _mmcss = MmcssTask::enable("Audio");

    let mut backoff = Duration::from_millis(250);
    let mut recovering = false;
    let mut paused_reported = false;
    let mut open_failures = 0u64;
    let mut last_open_error: Option<String> = None;
    let mut last_open_error_at: Option<Instant> = None;

    while !control.is_stopped() {
        if control.is_capture_paused() {
            if !paused_reported {
                stats.capture_online.store(false, Ordering::Release);
                stats.clear_input_level();
                stats.set_capture_desc("захват остановлен пользователем".to_string());
                control.bump_flush_epoch();
                send_event(
                    &events,
                    EventKind::Info,
                    "Захват остановлен: физический вход закрыт",
                );
                paused_reported = true;
            }
            sleep_interruptible(&control, Duration::from_millis(100));
            continue;
        }
        if paused_reported {
            paused_reported = false;
            send_event(&events, EventKind::Info, "Захват возобновляется");
        }

        match CaptureStream::open(&device.id, tuning) {
            Ok(mut stream) => {
                backoff = Duration::from_millis(250);
                open_failures = 0;
                last_open_error = None;
                last_open_error_at = None;
                stats
                    .capture_period_ms
                    .store(stream.info.period_ms().to_bits(), Ordering::Release);
                stats.capture_online.store(true, Ordering::Release);
                if recovering {
                    stats.capture_restarts.fetch_add(1, Ordering::Relaxed);
                    recovering = false;
                }
                stats.set_capture_desc(format!(
                    "{} | {} | период {:.1} мс, буфер {:.1} мс{}",
                    device.name,
                    stream.info.format.summary(),
                    stream.info.period_ms(),
                    stream.info.buffer_ms(),
                    if stream.info.low_latency {
                        ", low-latency"
                    } else {
                        ""
                    }
                ));
                send_event(
                    &events,
                    EventKind::Info,
                    format!(
                        "Вход открыт: {} | {} | период {:.1} мс, буфер {:.1} мс, задержка драйвера {:.2} мс{}",
                        device.name,
                        stream.info.format.summary(),
                        stream.info.period_ms(),
                        stream.info.buffer_ms(),
                        stream.info.endpoint_latency_ms,
                        if stream.info.low_latency {
                            " (IAudioClient3)"
                        } else {
                            ""
                        }
                    ),
                );
                control.bump_flush_epoch();

                let mut adapter =
                    CaptureRateAdapter::new(stream.info.format.sample_rate, INTERNAL_RATE);
                let mut raw = Vec::with_capacity(32_768);
                let mut converted = Vec::with_capacity(32_768);
                let mut last_packet = Instant::now();
                let mut last_overflow_warning: Option<Instant> = None;

                while !control.is_stopped() && !control.is_capture_paused() {
                    let ready = match stream.wait(200) {
                        Ok(ready) => ready,
                        Err(error) => {
                            send_event(
                                &events,
                                EventKind::Warning,
                                format!("Захват прерван: {error:#}"),
                            );
                            break;
                        }
                    };
                    if !ready {
                        if last_packet.elapsed() > Duration::from_secs(2) {
                            send_event(
                                &events,
                                EventKind::Warning,
                                "Захват не выдаёт данные 2 с — переоткрываю вход",
                            );
                            break;
                        }
                        continue;
                    }

                    raw.clear();
                    converted.clear();
                    let mut level = Level::default();
                    let read = match stream.read_into(&mut raw, channel_mode, &mut level) {
                        Ok(read) => read,
                        Err(error) => {
                            send_event(
                                &events,
                                EventKind::Warning,
                                format!("Ошибка чтения захвата: {error:#}"),
                            );
                            break;
                        }
                    };
                    if read.frames == 0 {
                        continue;
                    }
                    last_packet = Instant::now();
                    stats
                        .discontinuities
                        .fetch_add(read.discontinuities as u64, Ordering::Relaxed);
                    stats
                        .captured_frames
                        .fetch_add(read.frames as u64, Ordering::Relaxed);
                    stats.publish_input(level.finish(read.frames as usize));

                    adapter.process(&raw, &mut converted);
                    let dropped = producer.push_partial_slice(&converted).1.len();
                    if dropped > 0 {
                        stats
                            .dropped_capture
                            .fetch_add(dropped as u64, Ordering::Relaxed);
                        stats.overruns.fetch_add(1, Ordering::Relaxed);
                        control.request_flush();
                        let warn = last_overflow_warning
                            .map(|t| t.elapsed() > Duration::from_secs(1))
                            .unwrap_or(true);
                        if warn {
                            last_overflow_warning = Some(Instant::now());
                            send_event(
                                &events,
                                EventKind::Warning,
                                format!("Очередь захвата переполнена: потеряно {dropped} отсчётов"),
                            );
                        }
                    }
                    wake.set();
                }

                stats.capture_online.store(false, Ordering::Release);
                stats.clear_input_level();
                control.bump_flush_epoch();
                if !control.is_capture_paused() && !control.is_stopped() {
                    recovering = true;
                    send_event(
                        &events,
                        EventKind::Warning,
                        "Поток захвата закрыт, начинаю восстановление",
                    );
                }
            }
            Err(error) => {
                open_failures += 1;
                let text = describe_audio_error(&error);
                stats.capture_online.store(false, Ordering::Release);
                stats.clear_input_level();
                stats.set_capture_desc(format!("ошибка: {text}"));
                let repeat_due = last_open_error_at
                    .map(|at| at.elapsed() >= Duration::from_secs(10))
                    .unwrap_or(true);
                let changed = last_open_error.as_deref() != Some(text.as_str());
                if changed || repeat_due {
                    send_event(
                        &events,
                        EventKind::Error,
                        format!(
                            "Не удалось открыть вход «{}»: {text} (попытка {open_failures})",
                            device.name
                        ),
                    );
                    last_open_error = Some(text);
                    last_open_error_at = Some(Instant::now());
                }
            }
        }

        if control.is_stopped() {
            break;
        }
        sleep_interruptible(&control, backoff);
        backoff = (backoff * 2).min(Duration::from_secs(2));
    }

    stats.capture_online.store(false, Ordering::Release);
}

struct ProcessingThreadArgs {
    processor: Processor,
    control: Arc<Control>,
    stats: Arc<Stats>,
    events: Sender<Event>,
    wake: Arc<SharedEvent>,
    consumer: Consumer<f32>,
    sink: Sink,
}

#[derive(Clone)]
struct ProcHistogram {
    buckets: [u32; 128],
    count: u32,
}

impl ProcHistogram {
    fn new() -> Self {
        Self {
            buckets: [0; 128],
            count: 0,
        }
    }

    fn record(&mut self, micros: u32) {
        let index = (micros / 50).min(127) as usize;
        self.buckets[index] = self.buckets[index].saturating_add(1);
        self.count = self.count.saturating_add(1);
    }

    fn percentile(&self, fraction: f32) -> u32 {
        if self.count == 0 {
            return 0;
        }
        let target = (self.count as f32 * fraction).ceil() as u32;
        let mut cumulative = 0u32;
        for (index, count) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(*count);
            if cumulative >= target {
                return index as u32 * 50 + 25;
            }
        }
        6_425
    }

    fn reset(&mut self) {
        self.buckets.fill(0);
        self.count = 0;
    }
}

fn processing_thread(args: ProcessingThreadArgs) -> Result<()> {
    let ProcessingThreadArgs {
        mut processor,
        control,
        stats,
        events,
        wake,
        mut consumer,
        mut sink,
    } = args;
    let _mmcss = MmcssTask::enable("Audio");

    let mut last_epoch = control.flush_epoch();
    let mut was_muted = false;
    let mut scratch_in = vec![0.0f32; PROCESS_CHUNK];
    let mut scratch_out = Vec::with_capacity(PROCESS_CHUNK);
    let mut histogram = ProcHistogram::new();
    let mut last_output_warning: Option<Instant> = None;

    while !control.is_stopped() {
        let _ = wake.wait(100);

        let epoch = control.flush_epoch();
        let changed = epoch != last_epoch;
        if let Sink::VirtualMic(output) = &mut sink {
            let reset = control.take_flush_request() || changed;
            let idle = control.is_muted()
                || control.is_capture_paused()
                || !stats.capture_online.load(Ordering::Acquire);
            output.maintain(reset, idle, &stats)?;
            if idle || reset {
                drain_ring(&mut consumer);
                if reset || !was_muted {
                    processor.reset();
                }
                was_muted = idle;
                last_epoch = epoch;
                continue;
            }
        }
        if changed {
            drain_ring(&mut consumer);
            processor.reset();
            last_epoch = epoch;
            stats.flushes.fetch_add(1, Ordering::Relaxed);
        }

        if control.is_muted() {
            drain_ring(&mut consumer);
            if !was_muted {
                processor.reset();
                was_muted = true;
            }
            continue;
        }
        if control.is_capture_paused() {
            drain_ring(&mut consumer);
            continue;
        }
        was_muted = false;

        // Drain everything currently available. Capture packets may be larger
        // than PROCESS_CHUNK (especially before IAudioClient3 negotiation), and
        // processing only one chunk per wake would let the capture ring grow.
        loop {
            let available = consumer.slots();
            if available == 0 {
                break;
            }
            let wanted = available.min(PROCESS_CHUNK);
            let frames = consumer
                .pop_partial_slice(&mut scratch_in[..wanted])
                .0
                .len();
            if frames == 0 {
                break;
            }

            let started = Instant::now();
            // Coalesce slider events and never wait for the UI thread.
            if processor.voice.ready() {
                let pending = control
                    .pending_voice
                    .try_lock()
                    .ok()
                    .and_then(|mut slot| slot.take());
                if let Some(voice) = pending {
                    processor.voice.change(voice);
                }
            }
            processor.process(&scratch_in[..frames], &mut scratch_out);
            let micros = started.elapsed().as_micros().min(u32::MAX as u128) as u32;
            histogram.record(micros);
            stats.proc_max_us.fetch_max(micros, Ordering::Relaxed);
            if histogram.count >= 128 {
                let p50 = histogram.percentile(0.50);
                let p99 = histogram.percentile(0.99);
                stats.proc_p50_us.store(p50, Ordering::Relaxed);
                stats.proc_p99_us.store(p99, Ordering::Relaxed);
                histogram.reset();
            }

            let dropped = match &mut sink {
                Sink::Wasapi(producer) => producer.push_partial_slice(&scratch_out).1.len(),
                Sink::VirtualMic(output) => {
                    if control.is_stopped()
                        || control.is_muted()
                        || control.is_capture_paused()
                        || control.flush_epoch() != last_epoch
                    {
                        break;
                    }
                    output.write(&scratch_out, &control, &stats)?;
                    0
                }
            };
            if dropped > 0 {
                stats
                    .dropped_output
                    .fetch_add(dropped as u64, Ordering::Relaxed);
                control.request_flush();
                let warn = last_output_warning
                    .map(|t| t.elapsed() > Duration::from_secs(1))
                    .unwrap_or(true);
                if warn {
                    last_output_warning = Some(Instant::now());
                    send_event(
                        &events,
                        EventKind::Warning,
                        format!("Очередь вывода переполнена: потеряно {dropped} отсчётов"),
                    );
                }
            }
            stats
                .processed_frames
                .fetch_add(scratch_out.len() as u64, Ordering::Relaxed);
        }
    }
    Ok(())
}

struct RenderThreadArgs {
    device: DeviceInfo,
    tuning: StreamTuning,
    mode: Mode,
    control: Arc<Control>,
    stats: Arc<Stats>,
    events: Sender<Event>,
    consumer: Consumer<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RenderState {
    Waiting,
    Active,
}

fn render_thread(args: RenderThreadArgs) {
    let RenderThreadArgs {
        device,
        tuning,
        mode,
        control,
        stats,
        events,
        mut consumer,
    } = args;

    let _com = match ComGuard::init_mta() {
        Ok(guard) => guard,
        Err(error) => {
            send_event(
                &events,
                EventKind::Error,
                format!("COM в потоке вывода: {error:#}"),
            );
            return;
        }
    };
    let _mmcss = MmcssTask::enable("Audio");

    let mut backoff = Duration::from_millis(250);
    let mut recovering = false;

    while !control.is_stopped() {
        match RenderStream::open(&device.id, tuning) {
            Ok(mut stream) => {
                backoff = Duration::from_millis(250);
                let nominal = stream.info.format.sample_rate as f64 / INTERNAL_RATE as f64;
                let mut queue = QueueController::new(
                    control.requested_target_ms(),
                    stream.info.period_ms(),
                    mode,
                );
                stats.render_online.store(true, Ordering::Release);
                if recovering {
                    stats.render_restarts.fetch_add(1, Ordering::Relaxed);
                    recovering = false;
                }
                stats.set_render_desc(format!(
                    "{} | {} | период {:.1} мс, буфер {:.1} мс{}",
                    device.name,
                    stream.info.format.summary(),
                    stream.info.period_ms(),
                    stream.info.buffer_ms(),
                    if stream.info.low_latency {
                        ", low-latency"
                    } else {
                        ""
                    }
                ));
                send_event(
                    &events,
                    EventKind::Info,
                    format!(
                        "Выход открыт: {} | {} | период {:.1} мс, буфер {:.1} мс, задержка драйвера {:.2} мс{}",
                        device.name,
                        stream.info.format.summary(),
                        stream.info.period_ms(),
                        stream.info.buffer_ms(),
                        stream.info.endpoint_latency_ms,
                        if stream.info.low_latency {
                            " (IAudioClient3)"
                        } else {
                            ""
                        }
                    ),
                );
                let mut target_ms = 0.0;

                let format = stream.info.format.clone();
                let sample_rate = format.sample_rate as f32;
                let ceiling = if mode == Mode::Raw {
                    1.0
                } else {
                    10f32.powf(-1.0 / 20.0)
                };
                let fade_step = 1.0 / (0.005 * sample_rate);
                let mut resampler = StreamingResampler::new(nominal);
                let mut state = RenderState::Waiting;
                let mut gain = 0.0f32;
                let mut target_gain;
                let mut stopping = false;
                let mut last_epoch = control.flush_epoch();
                let mut last_event = Instant::now();
                // Size the scratch buffers for a full WASAPI callback, including
                // the sinc lookahead at the slowest allowed drift correction.
                let max_frames = stream.info.buffer_frames as usize;
                let mut input_batch = vec![0.0; resampler.max_input_needed(max_frames)];
                let mut mono = vec![0.0; max_frames];

                // A fresh render stream starts with stale samples in the queue.
                drain_ring(&mut consumer);
                resampler.reset();

                while !stopping {
                    if control.is_stopped() {
                        stopping = true;
                    }
                    let ready = match stream.wait(200) {
                        Ok(ready) => ready,
                        Err(error) => {
                            send_event(
                                &events,
                                EventKind::Warning,
                                format!("Вывод прерван: {error:#}"),
                            );
                            break;
                        }
                    };
                    if stopping && !ready {
                        break;
                    }
                    if !ready {
                        if last_event.elapsed() > Duration::from_secs(2) {
                            send_event(
                                &events,
                                EventKind::Warning,
                                "Вывод не получает события 2 с — переоткрываю устройство",
                            );
                            break;
                        }
                        continue;
                    }
                    last_event = Instant::now();

                    let epoch = control.flush_epoch();
                    if epoch != last_epoch {
                        drain_ring(&mut consumer);
                        resampler.reset();
                        state = RenderState::Waiting;
                        gain = 0.0;
                        last_epoch = epoch;
                        stats.flushes.fetch_add(1, Ordering::Relaxed);
                    }
                    if control.take_flush_request() {
                        drain_ring(&mut consumer);
                        resampler.reset();
                        state = RenderState::Waiting;
                        gain = 0.0;
                    }

                    let available = match stream.available_frames() {
                        Ok(frames) => frames,
                        Err(error) => {
                            send_event(
                                &events,
                                EventKind::Warning,
                                format!("Ошибка запроса буфера вывода: {error:#}"),
                            );
                            break;
                        }
                    };
                    if available == 0 {
                        continue;
                    }

                    let fill = consumer.slots();
                    let capture_ms =
                        f32::from_bits(stats.capture_period_ms.load(Ordering::Acquire));
                    let target = queue.target_ms(capture_ms);
                    if capture_ms > 0.0 && target != target_ms {
                        target_ms = target;
                        control.set_effective_target_ms(target);
                        stats.target_ms.store(target.to_bits(), Ordering::Relaxed);
                    }
                    stats.queue_ms.store(
                        (fill as f32 * 1000.0 / INTERNAL_RATE as f32).to_bits(),
                        Ordering::Relaxed,
                    );

                    if control.is_muted()
                        || control.is_capture_paused()
                        || (!stopping && !stats.capture_online.load(Ordering::Acquire))
                    {
                        // Mute/pause has priority: clear the backlog and play silence.
                        // A lost physical input must also produce silence, never stale audio.
                        drain_ring(&mut consumer);
                        state = RenderState::Waiting;
                        gain = 0.0;
                        let _ = stream.write_silence(available);
                        stats
                            .output_rms_db
                            .store((-120.0f32).to_bits(), Ordering::Relaxed);
                        stats
                            .output_peak_db
                            .store((-120.0f32).to_bits(), Ordering::Relaxed);
                        if stopping {
                            break;
                        }
                        continue;
                    }

                    if state == RenderState::Waiting {
                        resampler.reset();
                        let target_frames =
                            (target_ms * INTERNAL_RATE as f32 / 1000.0).ceil() as usize;
                        if target_ms > 0.0
                            && fill >= target_frames.max(resampler.input_needed(available as usize))
                        {
                            queue.reset_clock();
                            gain = 0.0;
                            target_gain = 1.0;
                            state = RenderState::Active;
                        } else {
                            let _ = stream.write_silence(available);
                            continue;
                        }
                    } else {
                        target_gain = if stopping { 0.0 } else { 1.0 };
                    }

                    let next = queue.next_ratio(fill, target_ms, nominal, resampler.ratio());
                    resampler.set_ratio(next);
                    stats.ratio_ppm.store(
                        ((next / nominal - 1.0) * 1_000_000.0) as i32,
                        Ordering::Relaxed,
                    );

                    let needed = resampler
                        .input_needed(available as usize)
                        .min(consumer.slots());
                    let (input, _) = consumer.pop_partial_slice(&mut input_batch[..needed]);
                    resampler.push(input);

                    let mono = &mut mono[..available as usize];
                    let produced = resampler.produce(mono);
                    let mut write_frames = available;
                    if produced < available as usize {
                        let padding = stream.info.buffer_frames - available;
                        if !stopping
                            && latency::can_defer(padding, produced as u32, stream.period_frames())
                        {
                            write_frames = produced as u32;
                        } else {
                            mono[produced..].fill(0.0);
                            if !stopping {
                                stats.underruns.fetch_add(1, Ordering::Relaxed);
                                queue.underrun();
                            }
                            state = RenderState::Waiting;
                        }
                    }

                    let mut output_level = Level::default();
                    for sample in mono.iter_mut().take(produced) {
                        if gain < target_gain {
                            gain = (gain + fade_step).min(target_gain);
                        } else if gain > target_gain {
                            gain = (gain - fade_step).max(target_gain);
                        }
                        let scaled = *sample * gain;
                        let value = if scaled.is_finite() {
                            scaled.clamp(-ceiling, ceiling)
                        } else {
                            0.0
                        };
                        *sample = value;
                        output_level.add(value);
                    }
                    if write_frames == 0 {
                        continue;
                    }
                    stats.publish_output(output_level.finish(produced));

                    let write_result = stream.write(write_frames, |dst| {
                        format.write_mono(
                            &mono[..write_frames as usize],
                            write_frames as usize,
                            dst,
                        );
                    });
                    if let Err(error) = write_result {
                        send_event(
                            &events,
                            EventKind::Warning,
                            format!("Ошибка записи в устройство вывода: {error:#}"),
                        );
                        break;
                    }
                    stats
                        .rendered_frames
                        .fetch_add(write_frames as u64, Ordering::Relaxed);

                    if stopping && gain <= 0.0 {
                        break;
                    }
                }

                stats.render_online.store(false, Ordering::Release);
                if !control.is_stopped() {
                    recovering = true;
                    send_event(
                        &events,
                        EventKind::Warning,
                        "Поток вывода закрыт, начинаю восстановление",
                    );
                }
            }
            Err(error) => {
                stats.render_online.store(false, Ordering::Release);
                stats.set_render_desc(format!("ошибка: {error:#}"));
                send_event(
                    &events,
                    EventKind::Error,
                    format!("Не удалось открыть выход «{}»: {error:#}", device.name),
                );
            }
        }

        if control.is_stopped() {
            break;
        }
        drain_ring(&mut consumer);
        sleep_interruptible(&control, backoff);
        backoff = (backoff * 2).min(Duration::from_secs(2));
    }

    stats.render_online.store(false, Ordering::Release);
}

pub struct ProcessMeter {
    last_cpu_100ns: u64,
    last_wall: Instant,
    cores: f32,
}

impl Default for ProcessMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessMeter {
    pub fn new() -> Self {
        Self {
            last_cpu_100ns: process_cpu_100ns(),
            last_wall: Instant::now(),
            cores: thread::available_parallelism()
                .map(|n| n.get() as f32)
                .unwrap_or(1.0),
        }
    }

    pub fn cpu_percent(&mut self) -> f32 {
        let cpu = process_cpu_100ns();
        let now = Instant::now();
        let wall = now.duration_since(self.last_wall).as_secs_f64();
        let cpu_delta = cpu.saturating_sub(self.last_cpu_100ns) as f64 / 10_000_000.0;
        self.last_cpu_100ns = cpu;
        self.last_wall = now;
        if wall <= 0.0 {
            return 0.0;
        }
        (cpu_delta / (wall * self.cores as f64) * 100.0) as f32
    }

    pub fn private_mib(&self) -> f32 {
        unsafe {
            let mut counters = PROCESS_MEMORY_COUNTERS_EX {
                cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            let ok = K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                counters.cb,
            );
            if ok.as_bool() {
                counters.PrivateUsage as f32 / (1024.0 * 1024.0)
            } else {
                0.0
            }
        }
    }
}

fn filetime_to_u64(time: FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
}

fn process_cpu_100ns() -> u64 {
    unsafe {
        let process = GetCurrentProcess();
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user).is_err() {
            return 0;
        }
        filetime_to_u64(kernel) + filetime_to_u64(user)
    }
}

fn format_time(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

/// Turn raw WASAPI HRESULTs into something actionable in the console.
fn describe_audio_error(error: &anyhow::Error) -> String {
    if let Some(win) = error.downcast_ref::<windows::core::Error>() {
        let code = win.code().0 as u32;
        let hint = match code {
            0x8889_0004 => Some("устройство отключено или больше не доступно"),
            0x8889_0008 => Some("устройство не поддерживает запрошенный формат"),
            0x8889_000A => Some("устройство занято в эксклюзивном режиме"),
            0x8889_0010 => Some("служба аудио Windows не запущена"),
            0x8007_0005 => Some("нет доступа к устройству"),
            _ => None,
        };
        if let Some(hint) = hint {
            return format!("{hint} (0x{code:08X})");
        }
    }
    format!("{error:#}")
}

fn print_events(events: &crossbeam_channel::Receiver<Event>, started: Instant) {
    while let Ok(event) = events.try_recv() {
        let marker = match event.kind {
            EventKind::Info => " ",
            EventKind::Warning => "!",
            EventKind::Error => "×",
        };
        println!(
            "[{}] {marker} {}",
            format_time(started.elapsed()),
            event.text
        );
    }
}

fn print_stats(
    stats: &Stats,
    control: &Control,
    meter: &mut ProcessMeter,
    elapsed: Duration,
    mode: Mode,
) {
    let input_rms = f32::from_bits(stats.input_rms_db.load(Ordering::Relaxed));
    let input_peak = f32::from_bits(stats.input_peak_db.load(Ordering::Relaxed));
    let output_rms = f32::from_bits(stats.output_rms_db.load(Ordering::Relaxed));
    let output_peak = f32::from_bits(stats.output_peak_db.load(Ordering::Relaxed));
    let queue = f32::from_bits(stats.queue_ms.load(Ordering::Relaxed));
    let target = f32::from_bits(stats.target_ms.load(Ordering::Relaxed));
    let p50 = stats.proc_p50_us.load(Ordering::Relaxed) as f32 / 1000.0;
    let p99 = stats.proc_p99_us.load(Ordering::Relaxed) as f32 / 1000.0;
    let p_max = stats.proc_max_us.load(Ordering::Relaxed) as f32 / 1000.0;
    let ppm = stats.ratio_ppm.load(Ordering::Relaxed);

    let capture_state = if stats.capture_online.load(Ordering::Relaxed) {
        if control.is_capture_paused() {
            "пауза"
        } else {
            "ок"
        }
    } else {
        "нет"
    };
    let render_state = if stats.render_online.load(Ordering::Relaxed) {
        "ок"
    } else {
        "нет"
    };
    let mute_state = if control.is_muted() {
        "ВЫКЛ"
    } else {
        "вкл"
    };

    println!(
        "\n[{}] {} | вход: {capture_state}, выход: {render_state}, звук: {mute_state}",
        format_time(elapsed),
        mode.label()
    );
    println!("  вход:  {}", stats.capture_desc());
    println!("  выход: {}", stats.render_desc());
    println!(
        "  уровень: вход {:>6.1} dBFS (пик {:>6.1}) / выход {:>6.1} dBFS (пик {:>6.1})",
        input_rms, input_peak, output_rms, output_peak
    );
    println!(
        "  очередь: {:>5.1} мс (цель {:>5.1}) | ресемплер {:>+6} ppm",
        queue, target, ppm
    );
    println!(
        "  обработка: p50 {:.2} мс, p99 {:.2} мс, max {:.2} мс | CPU {:.2}% | RAM {:.1} МиБ",
        p50,
        p99,
        p_max,
        meter.cpu_percent(),
        meter.private_mib()
    );
    println!(
        "  кадры: захват {} / обработка {} / вывод {} | потери {} + {}, недозаполнения {}, переполнения {}, сбои {}",
        stats.captured_frames.load(Ordering::Relaxed),
        stats.processed_frames.load(Ordering::Relaxed),
        stats.rendered_frames.load(Ordering::Relaxed),
        stats.dropped_capture.load(Ordering::Relaxed),
        stats.dropped_output.load(Ordering::Relaxed),
        stats.underruns.load(Ordering::Relaxed),
        stats.overruns.load(Ordering::Relaxed),
        stats.discontinuities.load(Ordering::Relaxed),
    );
    println!(
        "  переоткрытия: вход {} / выход {} | сбросов {}",
        stats.capture_restarts.load(Ordering::Relaxed),
        stats.render_restarts.load(Ordering::Relaxed),
        stats.flushes.load(Ordering::Relaxed),
    );
}

pub struct RunSummary {
    pub elapsed: Duration,
    pub captured: u64,
    pub processed: u64,
    pub rendered: u64,
    pub dropped: u64,
    pub underruns: u64,
    pub overruns: u64,
    pub p99_ms: f32,
    pub capture_restarts: u64,
    pub render_restarts: u64,
}

#[derive(Clone, Debug)]
pub struct EngineSnapshot {
    pub running: bool,
    pub muted: bool,
    pub capture_paused: bool,
    pub capture_online: bool,
    pub render_online: bool,
    pub capture_desc: String,
    pub render_desc: String,
    pub input_rms_db: f32,
    pub input_peak_db: f32,
    pub output_rms_db: f32,
    pub output_peak_db: f32,
    pub queue_ms: f32,
    pub target_ms: f32,
    pub ratio_ppm: i32,
    pub proc_p50_ms: f32,
    pub proc_p99_ms: f32,
    pub proc_max_ms: f32,
    pub captured_frames: u64,
    pub processed_frames: u64,
    pub rendered_frames: u64,
    pub dropped_capture: u64,
    pub dropped_output: u64,
    pub underruns: u64,
    pub overruns: u64,
    pub discontinuities: u64,
    pub capture_restarts: u64,
    pub render_restarts: u64,
    pub flushes: u64,
    pub elapsed_secs: f64,
    pub cpu_percent: f32,
    pub ram_mib: f32,
}

/// Headless live engine shared by the CLI and the desktop UI.
pub struct Engine {
    pub control: Arc<Control>,
    pub stats: Arc<Stats>,
    pub events: Receiver<Event>,
    pub event_tx: Sender<Event>,
    handles: Vec<(&'static str, JoinHandle<()>)>,
    started: Instant,
    meter: Mutex<ProcessMeter>,
}

impl Engine {
    /// Start capture, processing and render threads without console UI.
    pub fn start(config: RunConfig) -> Result<Self> {
        if !(5.0..=300.0).contains(&config.target_ms) {
            bail!("target-ms должен быть в диапазоне 5..300");
        }
        if let Some(period) = config.period_ms {
            if !(1..=100).contains(&period) {
                bail!("period-ms должен быть в диапазоне 1..100");
            }
        }

        let processor = Processor::new(config.mode, config.params, INTERNAL_RATE)
            .context("не удалось создать цепочку обработки")?;

        let control = Arc::new(Control::new(config.target_ms));
        let stats = Arc::new(Stats::new());
        let (event_tx, event_rx) = bounded::<Event>(128);
        let wake = SharedEvent::new()?;
        let tuning = StreamTuning {
            period_ms: config.period_ms,
        };
        let (capture_tx, capture_rx) = RingBuffer::<f32>::new(RING_CAPACITY);
        let (sink, render) = match config.output {
            Output::VirtualMic => {
                if virtual_mic::is_microphone(&config.input.name) {
                    bail!("Выберите физический микрофон на входе Sonvirel");
                }
                let output = native::NativeOutput::new(config.target_ms, config.mode)?;
                stats.set_render_desc(format!("{} • 48 kHz mono PCM32", virtual_mic::NAME));
                stats.render_online.store(true, Ordering::Release);
                (Sink::VirtualMic(Box::new(output)), None)
            }
            Output::Wasapi(device) => {
                let (tx, rx) = RingBuffer::new(RING_CAPACITY);
                (Sink::Wasapi(tx), Some((device, rx)))
            }
        };

        let mut handles: Vec<(&'static str, JoinHandle<()>)> = Vec::new();

        handles.push((
            "захват",
            thread::Builder::new()
                .name("sonvirel-capture".to_string())
                .spawn({
                    let args = CaptureThreadArgs {
                        device: config.input.clone(),
                        tuning,
                        channel_mode: config.channel_mode,
                        control: Arc::clone(&control),
                        stats: Arc::clone(&stats),
                        events: event_tx.clone(),
                        wake: Arc::clone(&wake),
                        producer: capture_tx,
                    };
                    move || capture_thread(args)
                })
                .context("не удалось запустить поток захвата")?,
        ));

        handles.push((
            "обработка",
            thread::Builder::new()
                .name("sonvirel-process".to_string())
                .spawn({
                    let args = ProcessingThreadArgs {
                        processor,
                        control: Arc::clone(&control),
                        stats: Arc::clone(&stats),
                        events: event_tx.clone(),
                        wake: Arc::clone(&wake),
                        consumer: capture_rx,
                        sink,
                    };
                    let on_error = (Arc::clone(&control), Arc::clone(&stats), event_tx.clone());
                    move || {
                        if let Err(err) = processing_thread(args) {
                            let (control, stats, events) = on_error;
                            stats.render_online.store(false, Ordering::Release);
                            send_event(&events, EventKind::Error, format!("{err:#}"));
                            control.stop();
                        }
                    }
                })
                .context("не удалось запустить поток обработки")?,
        ));

        if let Some((device, process_rx)) = render {
            handles.push((
                "вывод",
                thread::Builder::new()
                    .name("sonvirel-render".to_string())
                    .spawn({
                        let args = RenderThreadArgs {
                            device,
                            tuning,
                            mode: config.mode,
                            control: Arc::clone(&control),
                            stats: Arc::clone(&stats),
                            events: event_tx.clone(),
                            consumer: process_rx,
                        };
                        move || render_thread(args)
                    })
                    .context("не удалось запустить поток вывода")?,
            ));
        }

        Ok(Self {
            control,
            stats,
            events: event_rx,
            event_tx,
            handles,
            started: Instant::now(),
            meter: Mutex::new(ProcessMeter::new()),
        })
    }

    pub fn stop(&self) {
        self.control.stop();
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        let stats = &self.stats;
        let (cpu_percent, ram_mib) = match self.meter.lock() {
            Ok(mut meter) => (meter.cpu_percent(), meter.private_mib()),
            Err(_) => (0.0, 0.0),
        };
        EngineSnapshot {
            running: !self.control.is_stopped(),
            muted: self.control.is_muted(),
            capture_paused: self.control.is_capture_paused(),
            capture_online: stats.capture_online.load(Ordering::Relaxed),
            render_online: stats.render_online.load(Ordering::Relaxed),
            capture_desc: stats.capture_desc(),
            render_desc: stats.render_desc(),
            input_rms_db: f32::from_bits(stats.input_rms_db.load(Ordering::Relaxed)),
            input_peak_db: f32::from_bits(stats.input_peak_db.load(Ordering::Relaxed)),
            output_rms_db: f32::from_bits(stats.output_rms_db.load(Ordering::Relaxed)),
            output_peak_db: f32::from_bits(stats.output_peak_db.load(Ordering::Relaxed)),
            queue_ms: f32::from_bits(stats.queue_ms.load(Ordering::Relaxed)),
            target_ms: f32::from_bits(stats.target_ms.load(Ordering::Relaxed)),
            ratio_ppm: stats.ratio_ppm.load(Ordering::Relaxed),
            proc_p50_ms: stats.proc_p50_us.load(Ordering::Relaxed) as f32 / 1000.0,
            proc_p99_ms: stats.proc_p99_us.load(Ordering::Relaxed) as f32 / 1000.0,
            proc_max_ms: stats.proc_max_us.load(Ordering::Relaxed) as f32 / 1000.0,
            captured_frames: stats.captured_frames.load(Ordering::Relaxed),
            processed_frames: stats.processed_frames.load(Ordering::Relaxed),
            rendered_frames: stats.rendered_frames.load(Ordering::Relaxed),
            dropped_capture: stats.dropped_capture.load(Ordering::Relaxed),
            dropped_output: stats.dropped_output.load(Ordering::Relaxed),
            underruns: stats.underruns.load(Ordering::Relaxed),
            overruns: stats.overruns.load(Ordering::Relaxed),
            discontinuities: stats.discontinuities.load(Ordering::Relaxed),
            capture_restarts: stats.capture_restarts.load(Ordering::Relaxed),
            render_restarts: stats.render_restarts.load(Ordering::Relaxed),
            flushes: stats.flushes.load(Ordering::Relaxed),
            elapsed_secs: self.started.elapsed().as_secs_f64(),
            cpu_percent,
            ram_mib,
        }
    }

    pub fn drain_events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Stop the threads and wait for them to finish.
    pub fn join(&mut self) -> Result<RunSummary> {
        let mut join_error: Option<anyhow::Error> = None;
        for (name, handle) in std::mem::take(&mut self.handles) {
            match handle.join() {
                Ok(()) => {}
                Err(_) => {
                    join_error.get_or_insert_with(|| {
                        anyhow::anyhow!("поток {name} завершился с паникой")
                    });
                }
            }
        }
        if let Some(error) = join_error {
            return Err(error);
        }

        let stats = &self.stats;
        Ok(RunSummary {
            elapsed: self.started.elapsed(),
            captured: stats.captured_frames.load(Ordering::Relaxed),
            processed: stats.processed_frames.load(Ordering::Relaxed),
            rendered: stats.rendered_frames.load(Ordering::Relaxed),
            dropped: stats.dropped_capture.load(Ordering::Relaxed)
                + stats.dropped_output.load(Ordering::Relaxed),
            underruns: stats.underruns.load(Ordering::Relaxed),
            overruns: stats.overruns.load(Ordering::Relaxed),
            p99_ms: stats.proc_p99_us.load(Ordering::Relaxed) as f32 / 1000.0,
            capture_restarts: stats.capture_restarts.load(Ordering::Relaxed),
            render_restarts: stats.render_restarts.load(Ordering::Relaxed),
        })
    }
}

pub fn run(config: RunConfig) -> Result<RunSummary> {
    let hotkeys = config.hotkeys;
    let stats_interval = config.stats_interval.min(Duration::from_secs(30));
    let duration_limit = config.duration;
    let mode = config.mode;

    let mut engine = Engine::start(config)?;
    let control = Arc::clone(&engine.control);
    let stats = Arc::clone(&engine.stats);
    let started = engine.started;

    let control_for_signal = Arc::clone(&control);
    let _ = ctrlc::set_handler(move || {
        control_for_signal.stop();
    });

    crate::ui::spawn_console(Arc::clone(&control), engine.event_tx.clone());
    if hotkeys {
        crate::hotkeys::spawn(Arc::clone(&control), engine.event_tx.clone());
    }

    let mut next_stats = started + stats_interval;
    let mut meter = ProcessMeter::new();
    let mut stop_logged_at: Option<Instant> = None;

    loop {
        print_events(&engine.events, started);

        if control.is_stopped() {
            if stop_logged_at.is_none() {
                stop_logged_at = Some(Instant::now());
                println!("\nОстановка: закрываю потоки и вывожу остаток...");
            }
            if stop_logged_at
                .map(|t| t.elapsed() > Duration::from_millis(700))
                .unwrap_or(false)
            {
                break;
            }
        } else if let Some(duration) = duration_limit {
            if started.elapsed() >= duration {
                control.stop();
            }
        }

        if !control.is_stopped() && Instant::now() >= next_stats {
            print_stats(&stats, &control, &mut meter, started.elapsed(), mode);
            next_stats = Instant::now() + stats_interval;
        }

        thread::sleep(Duration::from_millis(50));
    }
    control.stop();

    let summary = engine.join()?;

    print_events(&engine.events, started);
    print_stats(&stats, &control, &mut meter, started.elapsed(), mode);
    Ok(summary)
}
