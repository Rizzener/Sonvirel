//! Very gentle downward expander. It only attenuates pauses and keeps the first
//! consonant of a phrase within a millisecond of full level.

pub struct Expander {
    envelope: f32,
    attack_coef: f32,
    release_coef: f32,
    gain_db: f32,
    gain_attack: f32,
    gain_release: f32,
    threshold_db: f32,
    ratio: f32,
    max_attenuation_db: f32,
    hold_samples: u32,
    hold_counter: u32,
}

impl Expander {
    pub fn new(sample_rate: f32, cleanup: f32) -> Self {
        let attack_ms = 1.0;
        let release_ms = 120.0;
        let gain_attack_ms = 1.5;
        let gain_release_ms = 180.0;
        Self {
            envelope: 0.0,
            attack_coef: time_coefficient(attack_ms, sample_rate),
            release_coef: time_coefficient(release_ms, sample_rate),
            gain_db: 0.0,
            gain_attack: time_coefficient(gain_attack_ms, sample_rate),
            gain_release: time_coefficient(gain_release_ms, sample_rate),
            threshold_db: -58.0,
            ratio: 1.35,
            max_attenuation_db: cleanup.clamp(0.0, 1.0) * 9.0,
            hold_samples: (0.045 * sample_rate) as u32,
            hold_counter: 0,
        }
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let magnitude = input.abs();
        let coef = if magnitude > self.envelope {
            self.attack_coef
        } else {
            self.release_coef
        };
        self.envelope = coef * self.envelope + (1.0 - coef) * magnitude;

        let envelope_db = 20.0 * (self.envelope + 1e-9).log10();
        let target_db = if envelope_db < self.threshold_db {
            self.hold_counter = self.hold_samples;
            let reduction = (envelope_db - self.threshold_db) * (self.ratio - 1.0);
            reduction.max(-self.max_attenuation_db)
        } else {
            if self.hold_counter > 0 {
                self.hold_counter -= 1;
                self.gain_db
            } else {
                0.0
            }
        };

        let gain_coef = if target_db > self.gain_db {
            self.gain_attack
        } else {
            self.gain_release
        };
        self.gain_db = gain_coef * self.gain_db + (1.0 - gain_coef) * target_db;
        input * 10f32.powf(self.gain_db / 20.0)
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain_db = 0.0;
        self.hold_counter = 0;
    }
}

fn time_coefficient(milliseconds: f32, sample_rate: f32) -> f32 {
    (-1.0 / (milliseconds * 0.001 * sample_rate)).exp()
}
