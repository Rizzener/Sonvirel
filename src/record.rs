//! Offline capture through the same processing chain, written to a WAV file.
//!
//! This is a diagnostic/test path. It deliberately uses the same `Processor`
//! and 48 kHz mono format as the live pipeline, but it runs on one thread and
//! is allowed to touch the disk.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::audio::endpoint::DeviceInfo;
use crate::audio::stream::{CaptureStream, StreamTuning};
use crate::audio::wave::{ChannelMode, INTERNAL_RATE, Level, dbfs};
use crate::dsp::{Mode, Parameters, Processor};
use crate::resample::CaptureRateAdapter;

const NN_FRAME: usize = 480;
const OFFLINE_BLOCK: usize = 960;

pub struct RecordConfig {
    pub device: DeviceInfo,
    pub path: PathBuf,
    pub seconds: f64,
    pub mode: Mode,
    pub params: Parameters,
    pub channel_mode: ChannelMode,
    pub period_ms: Option<u32>,
}

pub fn run(config: RecordConfig) -> Result<()> {
    if !config.seconds.is_finite() || !(1.0..=3600.0).contains(&config.seconds) {
        bail!("seconds должен быть в диапазоне 1..3600");
    }
    if config.mode == Mode::Rnnoise && !cfg!(feature = "rnnoise") {
        bail!("RNNoise недоступен: программа собрана без feature rnnoise");
    }

    println!("\nЗапись через обработку: {}", config.device.display());
    println!("Режим: {}", config.mode.label());
    let tuning = StreamTuning {
        period_ms: config.period_ms,
    };
    let mut stream = CaptureStream::open(&config.device.id, tuning)?;
    let format = stream.info.format.clone();
    println!(
        "Формат входа: {} | период {:.1} мс, буфер {:.1} мс",
        format.summary(),
        stream.info.period_ms(),
        stream.info.buffer_ms()
    );
    println!(
        "Пишу {:.1} с в {} (48 кГц, моно, f32 WAV). Нажмите Ctrl+C для остановки.\n",
        config.seconds,
        config.path.display()
    );

    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: INTERNAL_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(&config.path, spec)
        .with_context(|| format!("не удалось создать {}", config.path.display()))?;

    let mut processor = Processor::new(config.mode, config.params, INTERNAL_RATE)?;
    let mut adapter = CaptureRateAdapter::new(format.sample_rate, INTERNAL_RATE);
    let mut raw: Vec<f32> = Vec::with_capacity(32_768);
    let mut converted: Vec<f32> = Vec::with_capacity(32_768);
    let mut processed: Vec<f32> = Vec::with_capacity(32_768);
    let mut pending: Vec<f32> = Vec::with_capacity(OFFLINE_BLOCK * 2);
    let mut pending_at = 0usize;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_signal = Arc::clone(&stop);
    let _ = ctrlc::set_handler(move || {
        stop_for_signal.store(true, Ordering::Release);
    });

    let block = if config.mode == Mode::Rnnoise {
        NN_FRAME
    } else {
        OFFLINE_BLOCK
    };
    let started = Instant::now();
    let limit = Duration::from_secs_f64(config.seconds);
    let mut captured = 0u64;
    let mut written = 0u64;
    let mut level = Level::default();
    let mut max_process_us = 0u128;
    let mut last_packet = Instant::now();
    let mut disconnected = false;

    while !stop.load(Ordering::Acquire) && started.elapsed() < limit {
        let ready = stream.wait(200)?;
        if !ready {
            if last_packet.elapsed() > Duration::from_secs(3) {
                bail!("вход не выдаёт данные 3 с");
            }
            continue;
        }

        raw.clear();
        let read = stream.read_into(&mut raw, config.channel_mode, &mut Level::default())?;
        if read.frames == 0 {
            continue;
        }
        last_packet = Instant::now();
        disconnected |= read.discontinuities > 0;
        captured += read.frames as u64;

        converted.clear();
        adapter.process(&raw, &mut converted);
        pending.extend_from_slice(&converted);

        while pending.len() - pending_at >= block {
            let chunk = &pending[pending_at..pending_at + block];
            let process_started = Instant::now();
            processor.process(chunk, &mut processed);
            max_process_us = max_process_us.max(process_started.elapsed().as_micros());
            for sample in &processed {
                writer.write_sample(*sample)?;
                level.add(*sample);
                written += 1;
            }
            pending_at += block;
        }
        if pending_at > 0 {
            pending.drain(..pending_at);
            pending_at = 0;
        }
    }

    // Complete the last RNNoise frame with silence so the file does not lose
    // the tail of the final processed block.
    if config.mode == Mode::Rnnoise && !pending.is_empty() {
        pending.resize(NN_FRAME, 0.0);
        processor.process(&pending, &mut processed);
        for sample in &processed {
            writer.write_sample(*sample)?;
            level.add(*sample);
            written += 1;
        }
    } else if !pending.is_empty() {
        processor.process(&pending, &mut processed);
        for sample in &processed {
            writer.write_sample(*sample)?;
            level.add(*sample);
            written += 1;
        }
    }

    writer.finalize().context("не удалось завершить WAV")?;
    let level = level.finish(written as usize);

    println!("Готово: {}", config.path.display());
    println!(
        "  длительность: {:.2} с | входных кадров: {} | записано: {}",
        written as f64 / INTERNAL_RATE as f64,
        captured,
        written
    );
    println!(
        "  RMS {:>6.1} dBFS | пик {:>6.1} dBFS | max обработки {:.2} мс{}",
        dbfs(level.rms),
        dbfs(level.peak),
        max_process_us as f64 / 1000.0,
        if disconnected {
            " | были сбои WASAPI"
        } else {
            ""
        }
    );
    Ok(())
}
