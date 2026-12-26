//! Tauri backend for the Sonvirel control panel.
//!
//! The audio engine is the same headless `sonvirel::pipeline::Engine` used by
//! the CLI, so the desktop app does not duplicate the real-time path.

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sonvirel::audio::com::ComGuard;
use sonvirel::audio::endpoint::{self, DeviceInfo, Flow};
use sonvirel::audio::virtual_mic;
use sonvirel::audio::wave::ChannelMode;
use sonvirel::dsp::{BANDS, Mode, Parameters, Preset, Voice};
use sonvirel::pipeline::{Engine, EngineSnapshot, EventKind, Output, RunConfig};
use tauri::{AppHandle, Emitter, Manager, State};

mod usbip;

#[derive(Default)]
struct EngineState {
    engine: Mutex<Option<Engine>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceDto {
    id: String,
    name: String,
    is_default: bool,
    is_cable: bool,
    is_loopback: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DevicesDto {
    inputs: Vec<DeviceDto>,
    outputs: Vec<DeviceDto>,
    virtual_mic_error: Option<String>,
    usbip_missing: bool,
    default_input: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartRequest {
    input: String,
    output: String,
    mode: String,
    target_ms: f32,
    period_ms: Option<u32>,
    volume_db: f32,
    voice: VoiceDto,
    cleanup: f32,
    warmth: f32,
    softness: f32,
    evenness: f32,
    channel: String,
    force: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct LogEvent {
    kind: &'static str,
    text: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StatsDto {
    running: bool,
    muted: bool,
    capture_paused: bool,
    capture_online: bool,
    render_online: bool,
    capture_desc: String,
    render_desc: String,
    input_rms_db: f32,
    input_peak_db: f32,
    output_rms_db: f32,
    output_peak_db: f32,
    queue_ms: f32,
    target_ms: f32,
    ratio_ppm: i32,
    proc_p50_ms: f32,
    proc_p99_ms: f32,
    proc_max_ms: f32,
    captured_frames: u64,
    processed_frames: u64,
    rendered_frames: u64,
    dropped_capture: u64,
    dropped_output: u64,
    underruns: u64,
    overruns: u64,
    discontinuities: u64,
    capture_restarts: u64,
    render_restarts: u64,
    flushes: u64,
    elapsed_secs: f64,
    cpu_percent: f32,
    ram_mib: f32,
}

impl From<EngineSnapshot> for StatsDto {
    fn from(value: EngineSnapshot) -> Self {
        Self {
            running: value.running,
            muted: value.muted,
            capture_paused: value.capture_paused,
            capture_online: value.capture_online,
            render_online: value.render_online,
            capture_desc: value.capture_desc,
            render_desc: value.render_desc,
            input_rms_db: value.input_rms_db,
            input_peak_db: value.input_peak_db,
            output_rms_db: value.output_rms_db,
            output_peak_db: value.output_peak_db,
            queue_ms: value.queue_ms,
            target_ms: value.target_ms,
            ratio_ppm: value.ratio_ppm,
            proc_p50_ms: value.proc_p50_ms,
            proc_p99_ms: value.proc_p99_ms,
            proc_max_ms: value.proc_max_ms,
            captured_frames: value.captured_frames,
            processed_frames: value.processed_frames,
            rendered_frames: value.rendered_frames,
            dropped_capture: value.dropped_capture,
            dropped_output: value.dropped_output,
            underruns: value.underruns,
            overruns: value.overruns,
            discontinuities: value.discontinuities,
            capture_restarts: value.capture_restarts,
            render_restarts: value.render_restarts,
            flushes: value.flushes,
            elapsed_secs: value.elapsed_secs,
            cpu_percent: value.cpu_percent,
            ram_mib: value.ram_mib,
        }
    }
}

fn describe(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn looks_like_loopback(name: &str) -> bool {
    let lower = name.to_lowercase();
    virtual_mic::is_microphone(name)
        || endpoint::is_virtual_cable_input(name)
        || lower.contains("stereo mix")
        || lower.contains("what u hear")
        || lower.contains("loopback")
}

fn to_dto(device: DeviceInfo, capture: bool) -> DeviceDto {
    DeviceDto {
        is_cable: !capture && endpoint::is_virtual_cable_output(&device.name),
        is_loopback: capture && looks_like_loopback(&device.name),
        id: device.id,
        name: device.name,
        is_default: device.is_default,
    }
}

#[tauri::command]
fn list_devices() -> Result<DevicesDto, String> {
    let _com = ComGuard::init_mta().map_err(describe)?;
    let inputs = endpoint::list_devices(Flow::Capture).map_err(describe)?;
    let outputs = endpoint::list_devices(Flow::Render).map_err(describe)?;
    let default_input = endpoint::default_device(Flow::Capture)
        .ok()
        .map(|device| device.id);
    Ok(DevicesDto {
        inputs: inputs
            .into_iter()
            .map(|device| to_dto(device, true))
            .collect(),
        outputs: outputs
            .into_iter()
            .map(|device| to_dto(device, false))
            .collect(),
        virtual_mic_error: virtual_mic::probe().err().map(describe),
        usbip_missing: usbip::missing(),
        default_input,
    })
}

#[tauri::command]
async fn start_engine(
    state: State<'_, EngineState>,
    request: StartRequest,
) -> Result<StatsDto, String> {
    let _com = ComGuard::init_mta().map_err(describe)?;
    let input = endpoint::resolve(Flow::Capture, &request.input).map_err(describe)?;
    let output = Output::resolve(&request.output, request.force).map_err(describe)?;

    if looks_like_loopback(&input.name) && !request.force {
        return Err(format!(
            "Вход «{}» — устройство петли. Выберите микрофон или включите \
             «Небезопасный маршрут».",
            input.name
        ));
    }
    let mode = match request.mode.as_str() {
        "raw" => Mode::Raw,
        "filters" => Mode::Filters,
        "rnnoise" => Mode::Rnnoise,
        other => return Err(format!("Неизвестный режим: {other}")),
    };
    let channel_mode = match request.channel.as_str() {
        "mix" => ChannelMode::Mix,
        "left" => ChannelMode::Left,
        "right" => ChannelMode::Right,
        other => return Err(format!("Неизвестный канал: {other}")),
    };
    let params = Parameters {
        cleanup: request.cleanup,
        warmth: request.warmth,
        softness: request.softness,
        evenness: request.evenness,
        volume_db: request.volume_db,
        voice: request.voice.into(),
    };
    params.validate().map_err(describe)?;

    let mut guard = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано".to_string())?;
    if let Some(mut stopped) = guard.take_if(|e| e.control.is_stopped()) {
        stopped.join().map_err(describe)?;
    }
    if guard.is_some() {
        return Err("Обработка уже запущена".to_string());
    }

    let config = RunConfig {
        input,
        output,
        mode,
        params,
        channel_mode,
        target_ms: request.target_ms,
        period_ms: request.period_ms,
        stats_interval: Duration::from_secs(1),
        hotkeys: false,
        duration: None,
    };
    let engine = Engine::start(config).map_err(describe)?;
    let snapshot = StatsDto::from(engine.snapshot());
    *guard = Some(engine);
    Ok(snapshot)
}

#[tauri::command]
fn stop_engine(state: State<'_, EngineState>) -> Result<(), String> {
    let engine = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано".to_string())?
        .take();

    if let Some(mut engine) = engine {
        engine.stop();
        engine.join().map_err(describe)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct VoiceDto {
    eq: [f32; 10],
    pitch: i8,
    robot: bool,
}

impl From<VoiceDto> for Voice {
    fn from(value: VoiceDto) -> Self {
        Self {
            eq: value.eq,
            pitch: value.pitch,
            robot: value.robot,
        }
    }
}

#[derive(Serialize)]
struct VoicePanel {
    bands: [u32; 10],
    presets: Vec<(&'static str, VoiceDto)>,
}

#[tauri::command]
fn voice_panel() -> VoicePanel {
    use Preset::*;
    let presets = [
        ("Без изменений", Flat),
        ("Подкаст", Podcast),
        ("Чёткая речь", Clarity),
        ("Тёплый", Warm),
        ("Рация", Radio),
        ("Бас", Deep),
        ("Гелий", Helium),
        ("Робот", Robot),
    ]
    .into_iter()
    .map(|(name, preset)| {
        let Voice { eq, pitch, robot } = preset.settings();
        (name, VoiceDto { eq, pitch, robot })
    })
    .collect();
    VoicePanel {
        bands: BANDS,
        presets,
    }
}

#[tauri::command]
fn set_voice(state: State<'_, EngineState>, voice: VoiceDto) -> Result<(), String> {
    let guard = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано")?;
    let engine = guard.as_ref().ok_or("Обработка не запущена")?;
    engine.control.set_voice(voice.into()).map_err(describe)
}

#[tauri::command]
fn set_muted(state: State<'_, EngineState>, muted: bool) -> Result<StatsDto, String> {
    let guard = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано".to_string())?;
    let engine = guard
        .as_ref()
        .ok_or_else(|| "Обработка не запущена".to_string())?;
    engine.control.set_muted(muted);
    if muted {
        engine.control.request_flush();
    }
    Ok(StatsDto::from(engine.snapshot()))
}

#[tauri::command]
fn set_pause(state: State<'_, EngineState>, paused: bool) -> Result<StatsDto, String> {
    let guard = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано".to_string())?;
    let engine = guard
        .as_ref()
        .ok_or_else(|| "Обработка не запущена".to_string())?;
    engine.control.set_capture_paused(paused);
    if paused {
        engine.control.request_flush();
    }
    Ok(StatsDto::from(engine.snapshot()))
}

#[tauri::command]
fn get_status(state: State<'_, EngineState>) -> Result<Option<StatsDto>, String> {
    let guard = state
        .engine
        .lock()
        .map_err(|_| "Состояние движка заблокировано".to_string())?;
    Ok(guard
        .as_ref()
        .map(|engine| StatsDto::from(engine.snapshot())))
}

fn spawn_monitor(app: AppHandle) {
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(250));
            let state = app.state::<EngineState>();
            let Ok(guard) = state.engine.lock() else {
                continue;
            };
            let Some(engine) = guard.as_ref() else {
                continue;
            };

            // Emit while holding the lock: the stop command takes the engine under
            // the same lock, so the UI can never receive a stale "running" update
            // after it has already processed "stopped".
            let _ = app.emit("engine://stats", StatsDto::from(engine.snapshot()));
            for event in engine.drain_events() {
                let kind = match event.kind {
                    EventKind::Info => "info",
                    EventKind::Warning => "warning",
                    EventKind::Error => "error",
                };
                let _ = app.emit(
                    "engine://log",
                    LogEvent {
                        kind,
                        text: event.text,
                    },
                );
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(EngineState::default())
        .invoke_handler(tauri::generate_handler![
            list_devices,
            usbip::install_usbip,
            start_engine,
            stop_engine,
            voice_panel,
            set_voice,
            set_muted,
            set_pause,
            get_status
        ])
        .setup(|app| {
            spawn_monitor(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("не удалось собрать приложение Sonvirel")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                let state = app.state::<EngineState>();
                if let Ok(mut guard) = state.engine.lock()
                    && let Some(mut engine) = guard.take()
                {
                    engine.stop();
                    let _ = engine.join();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, capture: bool) -> DeviceDto {
        to_dto(
            DeviceInfo {
                id: "endpoint".into(),
                name: name.into(),
                is_default: true,
            },
            capture,
        )
    }

    #[test]
    fn default_virtual_inputs_are_flagged_as_loopbacks() {
        for name in [
            virtual_mic::NAME,
            "CABLE Output (VB-Audio Virtual Cable)",
            "Stereo Mix",
            "What U Hear",
            "USB Loopback",
        ] {
            let input = device(name, true);
            assert!(input.is_loopback, "{name}");
            assert!(!input.is_cable, "{name}");
        }
        assert!(!device("Microphone (USB Audio)", true).is_loopback);
    }

    #[test]
    fn frontend_receives_cable_flags_in_camel_case() {
        let output = device("CABLE Input (VB-Audio Virtual Cable)", false);
        let json = serde_json::to_value(output).unwrap();
        assert_eq!(json["isCable"], true);
        assert_eq!(json["isLoopback"], false);
        assert_eq!(json["isDefault"], true);
        assert!(!device("Headphones", false).is_cable);
    }

    #[test]
    fn voice_panel_presets_are_valid_engine_settings() {
        let panel = voice_panel();
        assert!(panel.bands.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(!panel.presets.is_empty());
        for (name, preset) in panel.presets {
            let voice = Voice::from(preset);
            assert!(voice.validate().is_ok(), "{name}");
            assert_eq!(voice.eq.len(), panel.bands.len());
        }
    }
}
