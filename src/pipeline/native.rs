//! Feed WaveRT from the DSP worker. One queue, no WASAPI render client.
use super::{Control, Level, Mode, Ordering, QueueController, Stats, StreamingResampler};
use crate::audio::virtual_mic::{BATCH, Connection};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

pub(super) struct NativeOutput {
    connection: Connection,
    resampler: StreamingResampler,
    queue: QueueController,
    idle: bool,
    heartbeat: Instant,
    underruns: u32,
    dropped: u32,
}

impl NativeOutput {
    pub fn new(target_ms: f32, mode: Mode) -> Result<Self> {
        ensure!(
            target_ms <= 70.0,
            "Для SonvirelMic выберите очередь 5..70 мс"
        );
        Ok(Self {
            connection: Connection::acquire()?,
            resampler: StreamingResampler::new(1.0),
            // The WaveRT timer consumes audio in approximately 1 ms increments.
            queue: QueueController::new(target_ms, 1.0, mode),
            idle: true,
            heartbeat: Instant::now(),
            underruns: 0,
            dropped: 0,
        })
    }

    pub fn maintain(&mut self, reset: bool, idle: bool, stats: &Stats) -> Result<()> {
        if reset || (idle && (!self.idle || self.heartbeat.elapsed() >= Duration::from_millis(250)))
        {
            self.connection.flush()?;
            self.heartbeat = Instant::now();
            self.resampler.reset();
            self.queue.reset_clock();
            stats.queue_ms.store(0, Ordering::Relaxed);
            stats.ratio_ppm.store(0, Ordering::Relaxed);
            stats.publish_output(Level::default().finish(0));
            stats.flushes.fetch_add(1, Ordering::Relaxed);
        }
        self.idle = idle;
        Ok(())
    }

    pub fn write(&mut self, input: &[f32], control: &Control, stats: &Stats) -> Result<()> {
        if input.is_empty() {
            return Ok(());
        }
        let capture_ms = f32::from_bits(stats.capture_period_ms.load(Ordering::Acquire));
        let target = self.queue.target_ms(capture_ms).min(70.0);
        control.set_effective_target_ms(target);
        stats.target_ms.store(target.to_bits(), Ordering::Relaxed);
        self.resampler.push(input);
        let mut block = [0.0; BATCH];
        let mut level = Level::default();
        let mut produced = 0;
        loop {
            let n = self.resampler.produce(&mut block);
            if n == 0 {
                break;
            }
            let status = self
                .connection
                .push(&block[..n], (target * 48.0).ceil() as u32)?;
            let gaps = status.underruns.wrapping_sub(self.underruns);
            stats.underruns.fetch_add(gaps as u64, Ordering::Relaxed);
            stats.dropped_output.fetch_add(
                status.dropped.wrapping_sub(self.dropped) as u64,
                Ordering::Relaxed,
            );
            self.underruns = status.underruns;
            self.dropped = status.dropped;
            if gaps != 0 {
                self.queue.underrun();
            }
            stats
                .queue_ms
                .store((status.queued as f32 / 48.0).to_bits(), Ordering::Relaxed);
            if status.primed != 0 {
                let ratio = self.queue.next_ratio(
                    status.queued as usize,
                    target,
                    1.0,
                    self.resampler.ratio(),
                );
                self.resampler.set_ratio(ratio);
            } else {
                self.queue.reset_clock();
                self.resampler.set_ratio(1.0);
            }
            stats.ratio_ppm.store(
                ((self.resampler.ratio() - 1.0) * 1e6).round() as i32,
                Ordering::Relaxed,
            );
            if status.running != 0 {
                stats.rendered_frames.fetch_add(n as u64, Ordering::Relaxed);
            }
            for &x in &block[..n] {
                level.add(x);
            }
            produced += n;
        }
        stats.publish_output(level.finish(produced));
        Ok(())
    }
}
