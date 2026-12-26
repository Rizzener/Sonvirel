//! Dynamic de-esser. A high-passed sidechain estimates sibilance and applies a
//! short broadband gain reduction. It does not permanently shelve the treble.

use super::biquad::Biquad;

pub struct Deesser {
    hp1: Biquad,
    hp2: Biquad,
    envelope: f32,
    attack_coef: f32,
    release_coef: f32,
    gain_db: f32,
    gain_attack: f32,
    gain_release: f32,
    threshold_db: f32,
    strength: f32,
}

impl Deesser {
    pub fn new(sample_rate: f32, softness: f32) -> Self {
        Self {
            hp1: Biquad::highpass(5_000.0, 0.707, sample_rate),
            hp2: Biquad::highpass(5_000.0, 0.707, sample_rate),
            envelope: 0.0,
            attack_coef: time_coefficient(1.0, sample_rate),
            release_coef: time_coefficient(35.0, sample_rate),
            gain_db: 0.0,
            gain_attack: time_coefficient(1.0, sample_rate),
            gain_release: time_coefficient(45.0, sample_rate),
            threshold_db: -34.0,
            strength: softness.clamp(0.0, 1.0),
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        if self.strength <= 0.0 {
            return input;
        }
        let high = self.hp2.process(self.hp1.process(input));
        let magnitude = high.abs();
        let coef = if magnitude > self.envelope {
            self.attack_coef
        } else {
            self.release_coef
        };
        self.envelope = coef * self.envelope + (1.0 - coef) * magnitude;

        let envelope_db = 20.0 * (self.envelope + 1e-9).log10();
        let target_db = if envelope_db > self.threshold_db {
            (-(envelope_db - self.threshold_db) * 0.5).max(-8.0 * self.strength)
        } else {
            0.0
        };
        let gain_coef = if target_db < self.gain_db {
            self.gain_attack
        } else {
            self.gain_release
        };
        self.gain_db = gain_coef * self.gain_db + (1.0 - gain_coef) * target_db;
        input * 10f32.powf(self.gain_db / 20.0)
    }

    pub fn reset(&mut self) {
        self.hp1.reset();
        self.hp2.reset();
        self.envelope = 0.0;
        self.gain_db = 0.0;
    }
}

fn time_coefficient(milliseconds: f32, sample_rate: f32) -> f32 {
    (-1.0 / (milliseconds * 0.001 * sample_rate)).exp()
}
