//! Zero-lookahead peak limiter with a hard sample ceiling at -1 dBFS.
//! The output clamp guarantees the ceiling even during a fast transient.

pub struct Limiter {
    ceiling: f32,
    envelope: f32,
    release_coef: f32,
    gain: f32,
}

impl Limiter {
    pub fn new(sample_rate: f32) -> Self {
        let ceiling = 10f32.powf(-1.0 / 20.0);
        Self {
            ceiling,
            envelope: 0.0,
            release_coef: (-1.0 / (0.120 * sample_rate)).exp(),
            gain: 1.0,
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let magnitude = input.abs();
        if magnitude > self.envelope {
            self.envelope = magnitude;
        } else {
            self.envelope =
                self.release_coef * self.envelope + (1.0 - self.release_coef) * magnitude;
        }

        let target = if self.envelope > self.ceiling {
            self.ceiling / self.envelope
        } else {
            1.0
        };
        if target < self.gain {
            self.gain = target;
        } else {
            self.gain = 0.999 * self.gain + 0.001 * target;
        }

        (input * self.gain).clamp(-self.ceiling, self.ceiling)
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = 1.0;
    }
}
