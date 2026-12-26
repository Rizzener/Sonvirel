//! Streaming windowed-sinc sample-rate conversion with a slowly adjustable ratio.
//!
//! The converter is output-driven: the caller asks for a number of output frames and
//! pushes input frames as they arrive. Ratio changes are expected to be tiny (clock
//! drift correction), so the anti-aliasing table is built once for the nominal ratio.

use std::collections::VecDeque;

const TAPS: usize = 32;
const PHASES: usize = 1024;
const HISTORY_CAPACITY: usize = 32_768;

#[derive(Clone)]
struct SincTable {
    taps: usize,
    phases: usize,
    coefficients: Vec<f32>,
}

impl SincTable {
    fn new(taps: usize, phases: usize, cutoff: f64) -> Self {
        // The last blend must approach the NEXT sample, not phase zero
        // at the old sample position. Include the kernel for fraction 1.0.
        let mut coefficients = vec![0.0f32; taps * (phases + 1)];
        let half = taps as f64 / 2.0;
        for phase in 0..=phases {
            let frac = phase as f64 / phases as f64;
            let mut sum = 0.0;
            for tap in 0..taps {
                let distance = tap as f64 - (half - 1.0) - frac;
                let x = distance / half;
                let window = if x.abs() <= 1.0 {
                    0.42 + 0.5 * (std::f64::consts::PI * x).cos()
                        + 0.08 * (2.0 * std::f64::consts::PI * x).cos()
                } else {
                    0.0
                };
                let arg = std::f64::consts::PI * cutoff * distance;
                let sinc = if arg.abs() < 1e-12 {
                    1.0
                } else {
                    arg.sin() / arg
                };
                let value = cutoff * sinc * window;
                coefficients[phase * taps + tap] = value as f32;
                sum += value;
            }
            if sum.abs() > 1e-12 {
                let norm = (1.0 / sum) as f32;
                for tap in 0..taps {
                    coefficients[phase * taps + tap] *= norm;
                }
            }
        }
        Self {
            taps,
            phases,
            coefficients,
        }
    }

    fn convolve(&self, history: &History, i0: u64, frac: f64) -> f32 {
        let phase = (frac * self.phases as f64) as usize;
        let phase = phase.min(self.phases - 1);
        let next_phase = phase + 1;
        let blend = (frac * self.phases as f64 - phase as f64) as f32;
        let a = &self.coefficients[phase * self.taps..(phase + 1) * self.taps];
        let b = &self.coefficients[next_phase * self.taps..(next_phase + 1) * self.taps];
        let first = i0 + 1 - self.taps as u64 / 2;

        let mut sum = 0.0f32;
        for tap in 0..self.taps {
            let sample = history.get(first + tap as u64).unwrap_or(0.0);
            let coefficient = a[tap] + (b[tap] - a[tap]) * blend;
            sum += sample * coefficient;
        }
        sum
    }
}

struct History {
    samples: VecDeque<f32>,
    start: u64,
    input_len: u64,
}

impl History {
    fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(HISTORY_CAPACITY),
            start: 0,
            input_len: 0,
        }
    }

    fn reset(&mut self) {
        self.samples.clear();
        self.start = 0;
        self.input_len = 0;
    }

    fn push(&mut self, values: &[f32]) {
        if values.is_empty() {
            return;
        }
        let needed = self.samples.len() + values.len();
        if needed > HISTORY_CAPACITY {
            // Normally the producer prunes aggressively. If a caller sends a huge
            // burst, retain the newest samples instead of allocating.
            let drop_count = needed - HISTORY_CAPACITY;
            for _ in 0..drop_count.min(self.samples.len()) {
                self.samples.pop_front();
                self.start += 1;
            }
        }
        self.samples.extend(values.iter().copied());
        self.input_len += values.len() as u64;
    }

    fn get(&self, absolute: u64) -> Option<f32> {
        if absolute < self.start {
            return None;
        }
        let offset = (absolute - self.start) as usize;
        self.samples.get(offset).copied()
    }

    fn prune(&mut self, keep_from: u64) {
        while self.start < keep_from {
            if self.samples.pop_front().is_none() {
                break;
            }
            self.start += 1;
        }
    }

    fn len(&self) -> u64 {
        self.input_len
    }
}

pub struct StreamingResampler {
    table: SincTable,
    history: History,
    next_position: f64,
    ratio: f64,
    nominal_ratio: f64,
}

impl StreamingResampler {
    pub fn new(nominal_ratio: f64) -> Self {
        let nominal_ratio = nominal_ratio.clamp(0.01, 100.0);
        let cutoff = (nominal_ratio.min(1.0) * 0.92).clamp(0.05, 0.98);
        let mut resampler = Self {
            table: SincTable::new(TAPS, PHASES, cutoff),
            history: History::new(),
            next_position: TAPS as f64 / 2.0,
            ratio: nominal_ratio,
            nominal_ratio,
        };
        // Warm the history with silence so the first real sample is not skipped by
        // the half-kernel start-up. This costs TAPS/2 samples (0.33 ms at 48 kHz).
        resampler.history.push(&[0.0; TAPS / 2]);
        resampler
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    pub fn set_ratio(&mut self, ratio: f64) {
        self.ratio = ratio.clamp(self.nominal_ratio * 0.98, self.nominal_ratio * 1.02);
    }

    pub fn reset(&mut self) {
        self.history.reset();
        self.history.push(&[0.0; TAPS / 2]);
        self.next_position = TAPS as f64 / 2.0;
        self.ratio = self.nominal_ratio;
    }

    pub fn push(&mut self, input: &[f32]) {
        self.history.push(input);
    }

    /// Produce up to `out.len()` samples. Returns the number actually written.
    pub fn produce(&mut self, out: &mut [f32]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let half = self.table.taps as u64 / 2;
        let mut produced = 0;
        for slot in out.iter_mut() {
            let i0 = self.next_position.floor() as u64;
            if i0.saturating_add(half) >= self.history.len() {
                break;
            }
            let frac = self.next_position - i0 as f64;
            *slot = self.table.convolve(&self.history, i0, frac);
            self.next_position += 1.0 / self.ratio;
            produced += 1;
        }
        if produced > 0 {
            let keep_from = self.next_position.floor() as u64;
            let keep_from = keep_from.saturating_sub(half + 4);
            self.history.prune(keep_from);
        }
        produced
    }

    pub fn produce_into(&mut self, out: &mut Vec<f32>, max_frames: usize) {
        let start = out.len();
        out.resize(start + max_frames, 0.0);
        let produced = self.produce(&mut out[start..]);
        out.truncate(start + produced);
    }

    /// How many input samples the converter already holds ahead of its next
    /// read position. The render path uses this to pull exactly what is needed
    /// and avoid growing the internal history on every callback.
    pub fn samples_ahead(&self) -> u64 {
        let position = self.next_position.floor() as u64;
        self.history.len().saturating_sub(position)
    }

    /// Scratch capacity for a full pull at the lowest permitted ratio.
    pub fn max_input_needed(&self, outputs: usize) -> usize {
        (outputs as f64 / (self.nominal_ratio * 0.98)).ceil() as usize + TAPS / 2 + 2
    }

    /// Number of input samples to append before `produce(outputs)` can emit
    /// `outputs` frames. Keeps a small fixed lookahead for the sinc kernel.
    pub fn input_needed(&self, outputs: usize) -> usize {
        if outputs == 0 {
            return 0;
        }
        let wanted =
            ((outputs - 1) as f64 / self.ratio).ceil() as u64 + self.table.taps as u64 / 2 + 2;
        wanted.saturating_sub(self.samples_ahead()) as usize
    }
}

/// Converts a capture stream to the internal 48 kHz mono rate. At 48 kHz the
/// adapter is a bit-exact pass-through and allocates nothing.
pub struct CaptureRateAdapter {
    resampler: Option<StreamingResampler>,
    ratio: f64,
}

impl CaptureRateAdapter {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        if input_rate == output_rate {
            Self {
                resampler: None,
                ratio: 1.0,
            }
        } else {
            let ratio = output_rate as f64 / input_rate as f64;
            Self {
                resampler: Some(StreamingResampler::new(ratio)),
                ratio,
            }
        }
    }

    #[cfg(test)]
    pub fn is_bypass(&self) -> bool {
        self.resampler.is_none()
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        match &mut self.resampler {
            None => out.extend_from_slice(input),
            Some(resampler) => {
                resampler.push(input);
                let expected = (input.len() as f64 * self.ratio).ceil() as usize + 2;
                resampler.produce_into(out, expected);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frames: usize, frequency: f64, rate: f64, offset: f64) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                (2.0 * std::f64::consts::PI * frequency * (i as f64 + offset) / rate).sin() as f32
            })
            .collect()
    }

    #[test]
    fn drift_correction_is_continuous_across_a_phase_wrap() {
        let table = SincTable::new(TAPS, PHASES, 0.92);
        let mut history = History::new();
        history.push(&sine(64, 8000.0, 48000.0, 0.0));
        let before = table.convolve(&history, 24, 1.0 - 1e-6);
        let after = table.convolve(&history, 25, 0.0);
        assert!((before - after).abs() < 1e-4, "{before} -> {after}");
    }

    #[test]
    fn identity_resampler_preserves_sine() {
        let input = sine(4096, 997.0, 48_000.0, 0.0);
        let mut resampler = StreamingResampler::new(1.0);
        resampler.push(&input);
        let mut out = vec![0.0; 4000];
        let produced = resampler.produce(&mut out);
        assert!(produced > 3960, "produced {produced}");

        // Output sample n is centred on input sample n. The converter needs TAPS/2
        // future samples before it can emit that output, but the sequence is not
        // shifted in time relative to the input.
        let start = 100;
        let mut signal = 0.0;
        let mut reference = 0.0;
        let mut dot = 0.0;
        for i in 0..1000 {
            let a = out[start + i];
            let b = input[start + i];
            signal += a * a;
            reference += b * b;
            dot += a * b;
        }
        let correlation = dot / (signal.sqrt() * reference.sqrt());
        assert!(correlation > 0.999, "correlation {correlation}");
    }

    #[test]
    fn downsampling_changes_length_but_stays_finite() {
        let input = sine(48_000, 440.0, 48_000.0, 0.0);
        let mut resampler = StreamingResampler::new(44_100.0 / 48_000.0);
        resampler.push(&input);
        let mut out = vec![0.0; 48_000];
        let produced = resampler.produce(&mut out);
        assert!(
            produced > 43_000 && produced < 45_000,
            "produced {produced}"
        );
        assert!(out[..produced].iter().all(|s| s.is_finite()));
    }

    #[test]
    fn capture_adapter_bypasses_at_48k() {
        let mut adapter = CaptureRateAdapter::new(48_000, 48_000);
        let input = [0.25, -0.5, 0.75];
        let mut out = Vec::new();
        adapter.process(&input, &mut out);
        assert_eq!(out, input);
        assert!(adapter.is_bypass());
    }

    #[test]
    fn render_pull_does_not_grow_history() {
        let mut resampler = StreamingResampler::new(1.0);
        let mut out = vec![0.0; 480];
        let mut pushed = 0u64;
        for block in 0..200 {
            let needed = resampler.input_needed(out.len());
            let batch: Vec<f32> = (0..needed)
                .map(|i| ((pushed + i as u64) as f32 * 0.01).sin())
                .collect();
            resampler.push(&batch);
            pushed += needed as u64;
            let produced = resampler.produce(&mut out);
            assert_eq!(produced, out.len(), "block {block}");
            assert!(
                resampler.samples_ahead() <= 64,
                "history crept to {} samples ahead",
                resampler.samples_ahead()
            );
        }
    }
}
