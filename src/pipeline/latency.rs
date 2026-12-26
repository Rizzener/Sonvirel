//! Render queue sizing and clock matching, in milliseconds of mono audio.

use crate::audio::wave::INTERNAL_RATE;
use crate::dsp::Mode;

// The denoiser publishes complete 10 ms frames even when WASAPI runs faster.
const DENOISE_MS: f32 = 10.0;

const MAX_EXTRA_MS: f32 = 30.0;
const MAX_PPM: f64 = 2_000.0;

pub(super) struct QueueController {
    requested_ms: f32,
    render_ms: f32,
    block_ms: f32,
    extra_ms: f32,
    error_ms: f64,
}

impl QueueController {
    pub fn new(requested_ms: f32, render_ms: f32, mode: Mode) -> Self {
        Self {
            requested_ms,
            render_ms,
            block_ms: if mode == Mode::Rnnoise {
                DENOISE_MS
            } else {
                0.0
            },
            extra_ms: 0.0,
            error_ms: 0.0,
        }
    }

    pub fn target_ms(&self, capture_ms: f32) -> f32 {
        // Measured *before* each render pull. Cover a pull, a producer interval
        // and a scheduler/sinc margin. WASAPI already buffers the submitted audio.
        let producer_ms = capture_ms.max(self.block_ms);
        let margin_ms = self.render_ms.clamp(1.5, 3.0);
        let floor = self.render_ms + producer_ms + margin_ms;
        (self.requested_ms.max(floor) + self.extra_ms).min(400.0)
    }

    pub fn underrun(&mut self) {
        // Keep the learned margin until the output device is reopened. Repeatedly
        // probing a known unstable depth would cause new gaps during speech.
        self.extra_ms = (self.extra_ms + self.render_ms.max(2.0)).min(MAX_EXTRA_MS);
    }

    pub fn reset_clock(&mut self) {
        self.error_ms = 0.0;
    }

    pub fn next_ratio(&mut self, fill: usize, target_ms: f32, nominal: f64, current: f64) -> f64 {
        // Average over several bursts, especially RNNoise's 480-frame blocks.
        // A fuller queue calls for a lower output/input ratio. Bound the slew
        // per second so shorter device periods do not increase pitch modulation.
        let dt = self.render_ms as f64;
        let error = fill as f64 * 1000.0 / INTERNAL_RATE as f64 - target_ms as f64;
        self.error_ms += dt / (250.0 + dt) * (error - self.error_ms);
        let ppm = (self.error_ms * 120.0).clamp(-MAX_PPM, MAX_PPM);
        let desired = nominal * (1.0 - ppm * 1e-6);
        let slew = nominal * dt * 2e-6;
        current + (desired - current).clamp(-slew, slew)
    }
}

/// If a packet is late, use WASAPI's queued audio until the next event.
/// No synthetic silence or reprime is necessary while a full period remains.
pub(super) fn can_defer(padding: u32, produced: u32, period: u32) -> bool {
    padding + produced >= period + period.div_ceil(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_matches_both_devices_and_denoiser_cadence() {
        let period = 128.0 / 48.0;
        let filters = QueueController::new(5.0, period, Mode::Filters);
        let rnnoise = QueueController::new(5.0, period, Mode::Rnnoise);
        assert!((filters.target_ms(period) - 8.0).abs() < 0.001);
        assert!(rnnoise.target_ms(period) >= 10.0 + period);
        assert_eq!(rnnoise.target_ms(period), filters.target_ms(10.0));
        assert_eq!(filters.target_ms(20.0), rnnoise.target_ms(20.0));
        assert_eq!(
            QueueController::new(37.0, 10.0, Mode::Raw).target_ms(10.0),
            37.0
        );
    }

    #[test]
    fn jitter_margin_is_bounded_and_survives_repriming() {
        let mut queue = QueueController::new(5.0, 3.0, Mode::Raw);
        let initial = queue.target_ms(3.0);
        queue.underrun();
        queue.reset_clock();
        assert_eq!(queue.target_ms(3.0), initial + 3.0);
        for _ in 0..100 {
            queue.underrun();
        }
        assert_eq!(queue.target_ms(3.0), initial + MAX_EXTRA_MS);
    }

    #[test]
    fn defer_only_if_padding_covers_next_callback_and_margin() {
        assert!(can_defer(152, 0, 128));
        assert!(can_defer(24, 120, 128));
        assert!(!can_defer(24, 119, 128));
        assert!(!can_defer(0, 0, 128));
    }

    #[test]
    fn small_queue_tracks_clock_drift_without_dropping_frames() {
        // Simulate 60 seconds at the 128-frame device minimum. The input
        // and output clocks drift in either direction and packet boundaries
        // move relative to one another over time.
        for mode in [Mode::Filters, Mode::Rnnoise] {
            for ppm in [-150.0, 150.0] {
                let period = 128.0 / 48.0;
                let mut queue = QueueController::new(5.0, period, mode);
                let target = queue.target_ms(period);
                let burst = if mode == Mode::Rnnoise { 480.0 } else { 128.0 };
                let mut ratio = 1.0;
                let mut consumed = 0.0;
                let mut started = false;
                for tick in 1..=22500 {
                    let captured = ((tick as f64 * (1.0 + ppm * 1e-6)).floor()) * 128.0;
                    let produced = (captured / burst).floor() * burst;
                    let fill = produced - consumed;
                    if !started && fill < f64::from(target) * 48.0 {
                        continue;
                    }
                    started = true;
                    assert!(
                        (128.0 + 16.0..1440.0).contains(&fill),
                        "{mode:?}, {ppm}: {fill}"
                    );
                    let next = queue.next_ratio(fill as usize, target, 1.0, ratio);
                    assert!((next - ratio).abs() <= 5.34e-6);
                    consumed += 128.0 / next;
                    ratio = next;
                }
                assert!(started);
            }
        }
    }
}
