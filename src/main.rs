use std::time::Duration;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use windows::Win32::System::Console::{SetConsoleCP, SetConsoleOutputCP};

use sonvirel::audio::com::ComGuard;
use sonvirel::audio::endpoint::{self, Flow};
use sonvirel::audio::wave::ChannelMode;
use sonvirel::dsp::{Mode, Parameters, Preset, Voice};
use sonvirel::pipeline::RunConfig;
use sonvirel::{pipeline, probe, record};

#[derive(clap::Args)]
struct VoiceOptions {
    /// Пресет эквалайзера и эффектов.
    #[arg(long, value_enum, default_value = "flat")]
    preset: Preset,
    /// 10 полос в дБ через запятую (63,125,250,500,1k,2k,3k,4k,8k,16k).
    #[arg(long, allow_hyphen_values = true, value_delimiter = ',')]
    eq: Option<Vec<f32>>,
    /// Сдвиг высоты в полутонах от −12 до +12.
    #[arg(long, allow_negative_numbers = true)]
    pitch: Option<i8>,
    /// Включить эффект робота.
    #[arg(long)]
    robot: bool,
}

impl VoiceOptions {
    fn settings(self) -> Result<Voice> {
        let mut voice = self.preset.settings();
        if let Some(eq) = self.eq {
            voice.eq = eq
                .try_into()
                .map_err(|_| anyhow::anyhow!("Укажите 10 полос EQ через запятую"))?;
        }
        if let Some(pitch) = self.pitch {
            voice.pitch = pitch;
        }
        voice.robot |= self.robot;
        voice.validate()?;
        Ok(voice)
    }
}

struct LiveOptions {
    voice: Voice,
    input: String,
    output: String,
    mode: Mode,
    target_ms: f32,
    period_ms: Option<u32>,
    stats_sec: u64,
    volume_db: f32,
    cleanup: f32,
    warmth: f32,
    softness: f32,
    evenness: f32,
    channel: ChannelMode,
    hotkeys: bool,
    force: bool,
    duration: Option<f64>,
}

#[derive(Parser)]
#[command(
    name = "sonvirel",
    version,
    about = "Низколатентная обработка микрофона для Windows (технический прототип)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ChannelArg {
    /// Смешать все каналы в моно.
    Mix,
    /// Использовать только левый канал.
    Left,
    /// Использовать только правый канал.
    Right,
}

impl From<ChannelArg> for ChannelMode {
    fn from(value: ChannelArg) -> Self {
        match value {
            ChannelArg::Mix => Self::Mix,
            ChannelArg::Left => Self::Left,
            ChannelArg::Right => Self::Right,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Показать активные устройства захвата и воспроизведения.
    Devices {
        /// Показать только устройства воспроизведения.
        #[arg(long, conflicts_with = "capture")]
        render: bool,
        /// Показать только устройства захвата.
        #[arg(long)]
        capture: bool,
    },
    /// Проверить устройства, форматы и наличие виртуального кабеля.
    Doctor,
    /// Кратко показать выбранные устройства и их форматы.
    Inspect {
        #[arg(long)]
        input: String,
        #[arg(long)]
        output: String,
    },
    /// Проверить микрофон: уровни каналов, фазу и шумовой пол.
    Probe {
        /// Вход: default, индекс из `devices`, часть имени или endpoint ID.
        #[arg(long, default_value = "default")]
        input: String,
        /// Длительность записи, секунд.
        #[arg(long, default_value = "6")]
        seconds: f64,
        /// Запросить низколатентный период IAudioClient3, мс.
        #[arg(long)]
        period_ms: Option<u32>,
    },
    /// Записать микрофон через обработку в WAV (48 кГц, моно, f32).
    Record {
        /// Вход: default, индекс из `devices`, часть имени или endpoint ID.
        #[arg(long, default_value = "default")]
        input: String,
        /// Путь к выходному WAV.
        #[arg(long, default_value = "sonvirel-record.wav")]
        out: std::path::PathBuf,
        /// Длительность записи, секунд.
        #[arg(long, default_value = "10")]
        seconds: f64,
        /// Режим обработки.
        #[arg(long, value_enum, default_value = "filters")]
        mode: Mode,
        /// Запросить низколатентный период IAudioClient3, мс.
        #[arg(long)]
        period_ms: Option<u32>,
        /// Усиление выхода, дБ.
        #[arg(long, default_value = "0")]
        volume_db: f32,
        #[command(flatten)]
        voice: VoiceOptions,
        /// Глубина очистки (0..1).
        #[arg(long, default_value = "1")]
        cleanup: f32,
        /// Тембр: низкая полка (-1..1).
        #[arg(long, default_value = "0.32")]
        warmth: f32,
        /// Мягкость де-эссера (0..1).
        #[arg(long, default_value = "0.5")]
        softness: f32,
        /// Ровность компрессора (0..1).
        #[arg(long, default_value = "0.5")]
        evenness: f32,
        /// Канал входа для многоканального микрофона.
        #[arg(long, value_enum, default_value = "mix")]
        channel: ChannelArg,
    },
    /// Запустить обработку микрофона в реальном времени.
    Run {
        /// Вход: default, индекс из `devices`, часть имени или endpoint ID.
        #[arg(long, default_value = "default")]
        input: String,
        /// Выход: default, индекс из `devices`, часть имени или endpoint ID.
        #[arg(long, default_value = "default")]
        output: String,
        /// Режим обработки.
        #[arg(long, value_enum, default_value = "filters")]
        mode: Mode,
        /// Нижняя граница очереди вывода в мс. Движок добавит запас по периодам устройств.
        #[arg(long, default_value = "5")]
        target_ms: f32,
        /// Запрос периода WASAPI, мс. Драйвер округлит до поддерживаемого значения.
        #[arg(long, default_value = "1")]
        period_ms: Option<u32>,
        /// Интервал вывода статистики, секунд.
        #[arg(long, default_value = "5")]
        stats_sec: u64,
        /// Усиление выхода, дБ.
        #[arg(long, default_value = "0")]
        volume_db: f32,
        #[command(flatten)]
        voice: VoiceOptions,
        /// Глубина очистки (0..1).
        #[arg(long, default_value = "1")]
        cleanup: f32,
        /// Тембр: низкая полка (-1..1).
        #[arg(long, default_value = "0.32")]
        warmth: f32,
        /// Мягкость де-эссера (0..1).
        #[arg(long, default_value = "0.5")]
        softness: f32,
        /// Ровность компрессора (0..1).
        #[arg(long, default_value = "0.5")]
        evenness: f32,
        /// Канал входа для многоканального микрофона.
        #[arg(long, value_enum, default_value = "mix")]
        channel: ChannelArg,
        /// Не регистрировать глобальные горячие клавиши.
        #[arg(long)]
        no_hotkeys: bool,
        /// Разрешить вывод на не-виртуальное устройство (риск обратной связи).
        #[arg(long)]
        force: bool,
        /// Остановиться через N секунд (для автоматических тестов).
        #[arg(long)]
        duration: Option<f64>,
    },
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Ошибка: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    unsafe {
        let _ = SetConsoleOutputCP(65001);
        let _ = SetConsoleCP(65001);
    }
    let cli = Cli::parse();
    let _com = ComGuard::init_mta()?;

    match cli.command {
        Command::Devices { render, capture } => {
            let flows: &[Flow] = if render {
                &[Flow::Render]
            } else if capture {
                &[Flow::Capture]
            } else {
                &[Flow::Capture, Flow::Render]
            };
            for flow in flows {
                print_devices(*flow)?;
            }
        }
        Command::Doctor => doctor()?,
        Command::Inspect { input, output } => inspect(&input, &output)?,
        Command::Probe {
            input,
            seconds,
            period_ms,
        } => {
            if !seconds.is_finite() || !(1.0..=60.0).contains(&seconds) {
                bail!("seconds должен быть в диапазоне 1..60");
            }
            let device = endpoint::resolve(Flow::Capture, &input)?;
            probe::run(probe::ProbeConfig {
                device,
                seconds,
                period_ms,
            })?;
        }
        Command::Record {
            input,
            out,
            seconds,
            mode,
            period_ms,
            volume_db,
            voice,
            cleanup,
            warmth,
            softness,
            evenness,
            channel,
        } => {
            if mode == Mode::Rnnoise && !cfg!(feature = "rnnoise") {
                bail!("RNNoise недоступен: программа собрана без feature rnnoise");
            }
            let params = Parameters {
                voice: voice.settings()?,
                cleanup,
                warmth,
                softness,
                evenness,
                volume_db,
            };
            params.validate()?;
            let device = endpoint::resolve(Flow::Capture, &input)?;
            record::run(record::RecordConfig {
                device,
                path: out,
                seconds,
                mode,
                params,
                channel_mode: channel.into(),
                period_ms,
            })?;
        }
        Command::Run {
            input,
            output,
            mode,
            target_ms,
            period_ms,
            stats_sec,
            volume_db,
            voice,
            cleanup,
            warmth,
            softness,
            evenness,
            channel,
            no_hotkeys,
            force,
            duration,
        } => run_live(LiveOptions {
            input,
            output,
            mode,
            target_ms,
            period_ms,
            stats_sec,
            volume_db,
            voice: voice.settings()?,
            cleanup,
            warmth,
            softness,
            evenness,
            channel: channel.into(),
            hotkeys: !no_hotkeys,
            force,
            duration,
        })?,
    }
    Ok(())
}

fn print_devices(flow: Flow) -> Result<()> {
    let list = endpoint::list_devices(flow)?;
    println!(
        "\n{} ({}):",
        match flow {
            Flow::Capture => "Устройства записи",
            Flow::Render => "Устройства воспроизведения",
        },
        list.len()
    );
    for (index, device) in list.iter().enumerate() {
        println!("  [{index}] {}", device.display());
        println!("      {}", device.id);
    }
    Ok(())
}

fn inspect(input: &str, output: &str) -> Result<()> {
    let input = endpoint::resolve(Flow::Capture, input)?;
    let output = endpoint::resolve(Flow::Render, output)?;
    println!("Вход:  {}", input.name);
    println!("  ID:  {}", input.id);
    println!("Выход: {}", output.name);
    println!("  ID:  {}", output.id);
    let input_device = endpoint::device_by_id(&input.id)?;
    let output_device = endpoint::device_by_id(&output.id)?;
    let input_format = endpoint::mix_format(&input_device)?;
    let output_format = endpoint::mix_format(&output_device)?;
    println!("  Формат входа:  {}", input_format.summary());
    println!("  Формат выхода: {}", output_format.summary());
    Ok(())
}

fn doctor() -> Result<()> {
    println!("Sonvirel: проверка звукового окружения\n");

    let inputs = endpoint::list_devices(Flow::Capture)?;
    let outputs = endpoint::list_devices(Flow::Render)?;
    println!("Активных входов: {}", inputs.len());
    println!("Активных выходов: {}", outputs.len());

    match endpoint::default_device(Flow::Capture) {
        Ok(device) => println!("Вход по умолчанию: {}", device.name),
        Err(error) => println!("Вход по умолчанию: недоступен ({error})"),
    }
    match endpoint::default_device(Flow::Render) {
        Ok(device) => println!("Выход по умолчанию: {}", device.name),
        Err(error) => println!("Выход по умолчанию: недоступен ({error})"),
    }

    let cables: Vec<_> = outputs
        .iter()
        .filter(|d| endpoint::is_virtual_cable_output(&d.name))
        .collect();
    if cables.is_empty() {
        println!(
            "\n[!] CABLE Input не найден. Для прототипа установите VB-CABLE отдельно:\n    https://vb-audio.com/Cable/"
        );
    } else {
        println!("\nНайден виртуальный кабель:");
        for cable in &cables {
            println!("  — {} ({})", cable.name, cable.id);
        }
        match inputs
            .iter()
            .find(|device| endpoint::is_virtual_cable_input(&device.name))
        {
            Some(device) => println!("  — {} (его выбирают приложения как микрофон)", device.name),
            None => println!(
                "  [!] CABLE Output со стороны записи не найден — переустановите VB-CABLE."
            ),
        }
        println!(
            "\nДля работы: --output \"CABLE Input\", а в приложении выберите микрофон\n«CABLE Output (VB-Audio Virtual Cable)»."
        );
    }

    let loop_risks: Vec<_> = inputs
        .iter()
        .filter(|d| looks_like_loopback(&d.name))
        .collect();
    if !loop_risks.is_empty() {
        println!("\n[!] Не выбирайте как физический вход:");
        for device in loop_risks {
            println!("  — {}", device.name);
        }
        println!("    Это устройства петли: возможна самовозбудимая обратная связь.");
    }

    for device in inputs.iter().take(8) {
        match endpoint::device_by_id(&device.id).and_then(|d| endpoint::mix_format(&d)) {
            Ok(format) => println!("\nВход «{}»: {}", device.name, format.summary()),
            Err(error) => println!("\nВход «{}»: ошибка формата: {error}", device.name),
        }
    }

    Ok(())
}

fn looks_like_loopback(name: &str) -> bool {
    let lower = name.to_lowercase();
    endpoint::is_virtual_cable_input(name)
        || lower.contains("stereo mix")
        || lower.contains("what u hear")
        || lower.contains("loopback")
}

fn run_live(input: LiveOptions) -> Result<()> {
    let input_device = endpoint::resolve(Flow::Capture, &input.input)?;
    let output_device = endpoint::resolve(Flow::Render, &input.output)?;

    if looks_like_loopback(&input_device.name) && !input.force {
        bail!(
            "Вход «{}» похож на устройство петли (CABLE Output / Stereo Mix). \
             Выберите физический микрофон или добавьте --force для осознанного теста.",
            input_device.name
        );
    }
    if !endpoint::is_virtual_cable_output(&output_device.name) {
        if !input.force {
            bail!(
                "«{}» не похоже на CABLE Input. Чтобы не отправить микрофон в колонки, \
                 укажите виртуальный кабель (--output \"CABLE Input\") или добавьте --force, \
                 если уверены в маршрутизации.",
                output_device.name
            );
        }
        println!(
            "[!] Выход «{}» не является виртуальным кабелем — включён режим --force.",
            output_device.name
        );
    }

    if input.mode == Mode::Rnnoise && !cfg!(feature = "rnnoise") {
        bail!("RNNoise недоступен: программа собрана без feature rnnoise");
    }
    let params = Parameters {
        cleanup: input.cleanup,
        warmth: input.warmth,
        softness: input.softness,
        evenness: input.evenness,
        volume_db: input.volume_db,
        voice: input.voice,
    };
    params.validate()?;

    let duration = match input.duration {
        Some(seconds) if seconds.is_finite() && seconds > 0.0 => {
            Some(Duration::from_secs_f64(seconds.min(86_400.0)))
        }
        Some(_) => bail!("duration должен быть положительным числом секунд"),
        None => None,
    };

    let config = RunConfig {
        input: input_device.clone(),
        output: output_device.clone(),
        mode: input.mode,
        params,
        channel_mode: input.channel,
        target_ms: input.target_ms,
        period_ms: input.period_ms,
        stats_interval: Duration::from_secs(input.stats_sec.clamp(1, 60)),
        hotkeys: input.hotkeys,
        duration,
    };

    println!("\nSonvirel — технический прототип");
    println!("  вход:  {}", input_device.display());
    println!("  выход: {}", output_device.display());
    println!("  режим: {}", input.mode.label());
    println!(
        "  параметры: cleanup {:.2}, warmth {:+.2}, softness {:.2}, evenness {:.2}, volume {:+.1} дБ",
        params.cleanup, params.warmth, params.softness, params.evenness, params.volume_db
    );
    println!(
        "  канал: {}, целевая очередь: {:.1} мс{}",
        input.channel.label(),
        input.target_ms,
        input
            .period_ms
            .map(|p| format!(", запрошен период {p} мс"))
            .unwrap_or_default()
    );
    println!("\nВ Discord/Telegram/OBS выберите микрофон «CABLE Output (VB-Audio Virtual Cable)».");
    println!("Управление: m — звук, p — захват, q — выход (Enter после команды).");
    if input.hotkeys {
        println!("Глобальные клавиши: назначаю, фактические комбинации появятся в логе.\n");
    } else {
        println!();
    }

    let summary = pipeline::run(config)?;

    println!("\nИтог");
    println!(
        "  длительность: {:.1} с | кадры: захват {}, обработка {}, вывод {}",
        summary.elapsed.as_secs_f64(),
        summary.captured,
        summary.processed,
        summary.rendered
    );
    println!(
        "  потери: {} | недозаполнения: {} | переполнения: {} | p99 обработки: {:.2} мс",
        summary.dropped, summary.underruns, summary.overruns, summary.p99_ms
    );
    println!(
        "  переоткрытия: вход {} / выход {}",
        summary.capture_restarts, summary.render_restarts
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_defaults_request_a_short_period_and_adaptive_queue() {
        let Command::Run {
            target_ms,
            period_ms,
            ..
        } = Cli::try_parse_from(["sonvirel", "run"]).unwrap().command
        else {
            unreachable!();
        };
        assert_eq!((target_ms, period_ms), (5.0, Some(1)));
    }

    #[test]
    fn run_and_record_apply_the_same_voice_overrides() {
        for command in ["run", "record"] {
            let cli = Cli::try_parse_from([
                "sonvirel",
                command,
                "--preset",
                "deep",
                "--pitch",
                "-2",
                "--eq=-3,1,1,-2,0,1,2,1,0,0",
                "--robot",
            ])
            .unwrap();
            let voice = match cli.command {
                Command::Record { voice, .. } | Command::Run { voice, .. } => {
                    voice.settings().unwrap()
                }
                _ => unreachable!(),
            };
            assert_eq!(voice.eq[0], -3.0);
            assert_eq!(voice.pitch, -2);
            assert!(voice.robot);
        }
    }
}
