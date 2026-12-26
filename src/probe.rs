//! Microphone diagnostics: per-channel levels, phase and noise floor.

use std::time::{Duration, Instant};

use anyhow::Result;

use crate::audio::endpoint::DeviceInfo;
use crate::audio::stream::{CaptureStream, StreamTuning};
use crate::audio::wave::{WaveFormat, dbfs};

const WINDOW_MS: f64 = 20.0;
const SILENCE_DBFS: f32 = -60.0;

pub struct ProbeConfig {
    pub device: DeviceInfo,
    pub seconds: f64,
    pub period_ms: Option<u32>,
}

struct ChannelStats {
    name: String,
    sum_sq: f64,
    peak: f32,
    dc: f64,
    frames: u64,
    clipped: u64,
    zero_crossings: u64,
    last_sign: i8,
    windows_db: Vec<f32>,
    window_sq: f64,
    window_frames: usize,
}

impl ChannelStats {
    fn new(name: String) -> Self {
        Self {
            name,
            sum_sq: 0.0,
            peak: 0.0,
            dc: 0.0,
            frames: 0,
            clipped: 0,
            zero_crossings: 0,
            last_sign: 0,
            windows_db: Vec::new(),
            window_sq: 0.0,
            window_frames: 0,
        }
    }

    fn add(&mut self, sample: f32, window_target: usize) {
        self.frames += 1;
        self.sum_sq += (sample as f64) * (sample as f64);
        self.peak = self.peak.max(sample.abs());
        self.dc += sample as f64;
        if sample.abs() >= 0.999 {
            self.clipped += 1;
        }
        let sign = if sample > 0.0 {
            1
        } else if sample < 0.0 {
            -1
        } else {
            0
        };
        if sign != 0 {
            if self.last_sign != 0 && sign != self.last_sign {
                self.zero_crossings += 1;
            }
            self.last_sign = sign;
        }

        self.window_sq += (sample as f64) * (sample as f64);
        self.window_frames += 1;
        if self.window_frames >= window_target {
            self.finish_window();
        }
    }

    fn finish_window(&mut self) {
        if self.window_frames == 0 {
            return;
        }
        let rms = (self.window_sq / self.window_frames as f64).sqrt() as f32;
        self.windows_db.push(dbfs(rms));
        self.window_sq = 0.0;
        self.window_frames = 0;
    }

    fn rms(&self) -> f32 {
        if self.frames == 0 {
            return 0.0;
        }
        (self.sum_sq / self.frames as f64).sqrt() as f32
    }

    fn percentile(&self, fraction: f64) -> f32 {
        if self.windows_db.is_empty() {
            return -120.0;
        }
        let mut values = self.windows_db.clone();
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let index = ((values.len() - 1) as f64 * fraction).round() as usize;
        values[index]
    }

    fn silence_percent(&self) -> f32 {
        if self.windows_db.is_empty() {
            return 100.0;
        }
        let silent = self
            .windows_db
            .iter()
            .filter(|value| **value < SILENCE_DBFS)
            .count();
        silent as f32 * 100.0 / self.windows_db.len() as f32
    }
}

pub fn run(config: ProbeConfig) -> Result<()> {
    println!("\nПроверка входа: {}", config.device.display());
    let tuning = StreamTuning {
        period_ms: config.period_ms,
    };
    let mut stream = CaptureStream::open(&config.device.id, tuning)?;
    let format = stream.info.format.clone();
    let channels = format.channels as usize;
    let window_target = (format.sample_rate as f64 * WINDOW_MS / 1000.0).round() as usize;
    let window_target = window_target.max(1);

    println!(
        "Формат: {} | период {:.1} мс, буфер {:.1} мс{}",
        format.summary(),
        stream.info.period_ms(),
        stream.info.buffer_ms(),
        if stream.info.low_latency {
            " (IAudioClient3)"
        } else {
            ""
        }
    );
    if stream.info.min_period_ms > 0.0 {
        println!(
            "Драйвер: период по умолчанию {:.1} мс, минимальный {:.1} мс",
            stream.info.default_period_ms, stream.info.min_period_ms
        );
    }
    println!(
        "Запись {:.1} с. Сейчас говорите обычным голосом, затем помолчите.\n",
        config.seconds
    );

    let mut stats: Vec<ChannelStats> = (0..channels)
        .map(|index| ChannelStats::new(channel_name(index, channels)))
        .collect();
    let mut pair = PairStats::default();
    let mut total_frames = 0u64;
    let mut packets = 0u64;
    let mut silent_packets = 0u64;
    let mut discontinuities = 0u64;

    let started = Instant::now();
    let limit = Duration::from_secs_f64(config.seconds);
    let mut raw = Vec::with_capacity(65_536);

    while started.elapsed() < limit {
        if !stream.wait(200)? {
            continue;
        }
        raw.clear();
        let read = stream.read_raw_into(&mut raw)?;
        if read.frames == 0 {
            continue;
        }
        packets += 1;
        silent_packets += read.silent_packets as u64;
        discontinuities += read.discontinuities as u64;
        total_frames += read.frames as u64;

        for frame in 0..read.frames as usize {
            for (index, channel) in stats.iter_mut().enumerate() {
                let sample = format.read_channel(&raw, frame, index)?;
                channel.add(sample, window_target);
            }
            if channels >= 2 {
                let left = format.read_channel(&raw, frame, 0)?;
                let right = format.read_channel(&raw, frame, 1)?;
                pair.add(left, right);
            }
        }
    }

    for channel in &mut stats {
        channel.finish_window();
    }

    print_report(
        &format,
        &stats,
        &pair,
        config.seconds,
        total_frames,
        packets,
        silent_packets,
        discontinuities,
    );
    Ok(())
}

#[derive(Default)]
struct PairStats {
    sum_lr: f64,
    sum_l: f64,
    sum_r: f64,
    sum_mid: f64,
    sum_side: f64,
    frames: u64,
}

impl PairStats {
    fn add(&mut self, left: f32, right: f32) {
        let l = left as f64;
        let r = right as f64;
        let mid = (l + r) * 0.5;
        let side = (l - r) * 0.5;
        self.sum_lr += l * r;
        self.sum_l += l * l;
        self.sum_r += r * r;
        self.sum_mid += mid * mid;
        self.sum_side += side * side;
        self.frames += 1;
    }

    fn correlation(&self) -> f32 {
        if self.sum_l <= 0.0 || self.sum_r <= 0.0 {
            return 0.0;
        }
        (self.sum_lr / (self.sum_l.sqrt() * self.sum_r.sqrt())) as f32
    }

    fn side_to_mid_db(&self) -> f32 {
        if self.sum_mid <= 0.0 {
            return -120.0;
        }
        (10.0 * (self.sum_side / self.sum_mid).log10()) as f32
    }
}

fn channel_name(index: usize, channels: usize) -> String {
    match (channels, index) {
        (1, _) => "моно".to_string(),
        (2, 0) => "левый".to_string(),
        (2, 1) => "правый".to_string(),
        _ => format!("канал {}", index + 1),
    }
}

#[allow(clippy::too_many_arguments)]
fn print_report(
    format: &WaveFormat,
    stats: &[ChannelStats],
    pair: &PairStats,
    seconds: f64,
    total_frames: u64,
    packets: u64,
    silent_packets: u64,
    discontinuities: u64,
) {
    println!("Формат: {}", format.summary());
    println!(
        "Собрано: {:.2} с (запрошено {:.1}), {} кадров, {} пакетов (WASAPI-тишина: {}, сбоев: {})",
        total_frames as f64 / format.sample_rate.max(1) as f64,
        seconds,
        total_frames,
        packets,
        silent_packets,
        discontinuities
    );

    for channel in stats {
        println!("\n[{}]", channel.name);
        println!(
            "  RMS {:>6.1} dBFS | пик {:>6.1} dBFS | DC {:+.6} | клипов {} ({:.3}%)",
            dbfs(channel.rms()),
            dbfs(channel.peak),
            channel.dc / channel.frames.max(1) as f64,
            channel.clipped,
            channel.clipped as f64 * 100.0 / channel.frames.max(1) as f64
        );
        println!(
            "  20-мс RMS: p10 {:>6.1} (шум), p50 {:>6.1}, p90 {:>6.1} dBFS | тишина {:.1}%",
            channel.percentile(0.10),
            channel.percentile(0.50),
            channel.percentile(0.90),
            channel.silence_percent()
        );
        let zcr = channel.zero_crossings as f64 * format.sample_rate as f64
            / channel.frames.max(1) as f64;
        println!("  пересечений нуля: {:.0} Гц (оценка)", zcr);
    }

    if stats.len() >= 2 {
        println!("\n[стерео]");
        println!(
            "  корреляция L/R {:+.3} | side/mid {:+.1} дБ",
            pair.correlation(),
            pair.side_to_mid_db()
        );
        let difference = (dbfs(stats[0].rms()) - dbfs(stats[1].rms())).abs();
        println!("  разница уровней: {:.1} дБ", difference);
    }

    println!("\n[вывод]");
    let mut advice = 0;
    for channel in stats {
        if channel.rms() < 1e-4 {
            println!(
                "  — «{}» практически молчит (< -80 dBFS). Проверьте уровень/разрешение микрофона в Windows.",
                channel.name
            );
            advice += 1;
        } else if channel.peak < 0.0316 {
            println!(
                "  — «{}» очень тихий (пик ниже -30 dBFS). Увеличьте усиление входа Windows или используйте --volume-db.",
                channel.name
            );
            advice += 1;
        }
        if channel.clipped > 0 {
            println!(
                "  — «{}» клиппирует ({} отсчётов). Уменьшите уровень входа Windows.",
                channel.name, channel.clipped
            );
            advice += 1;
        }
        if channel.percentile(0.10) > -50.0 && channel.silence_percent() < 5.0 {
            println!(
                "  — у «{}» высокий шумовой пол ({:.1} dBFS). Проверьте «Усиление микрофона» и шумоподавление.",
                channel.name,
                channel.percentile(0.10)
            );
            advice += 1;
        }
    }

    if stats.len() >= 2 {
        let correlation = pair.correlation();
        if correlation < -0.5 {
            println!(
                "  — каналы в противофазе (корреляция {correlation:+.2}); режим mix может подавить звук. Выберите --channel left/right."
            );
            advice += 1;
        } else if correlation > 0.98 {
            println!("  — каналы почти идентичны; режим mix безопасен.");
        } else if correlation < 0.2 {
            println!(
                "  — каналы различаются (корреляция {correlation:+.2}); mix может добавить шум. Сравните --channel left/right."
            );
            advice += 1;
        }
    }
    if advice == 0 {
        println!("  — явных проблем не найдено. Уровень и шумовой пол выглядят рабочими.");
    }
    println!();
}
