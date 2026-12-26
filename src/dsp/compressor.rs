//! Feed-forward compressor with a slow detector. This is the fast levelling
//! stage; the very slow automatic gain is deliberately capped by `makeup`.

pub struct Compressor {
    envelope: f32,
    attack_coef: f32,
    release_coef: f32,
    gain_db: f32,
    gain_attack: f32,
    gain_release: f32,
    threshold_db: f32,
    ratio: f32,
    makeup_db: f32,
    max_reduction_db: f32,
}

impl Compressor {
    pub fn new(sample_rate: f32, evenness: f32) -> Self {
        let evenness = evenness.clamp(0.0, 1.0);
        Self {
            envelope: 0.0,
            attack_coef: time_coefficient(6.0, sample_rate),
            release_coef: time_coefficient(90.0, sample_rate),
            gain_db: 0.0,
            gain_attack: time_coefficient(8.0, sample_rate),
            gain_release: time_coefficient(160.0, sample_rate),
            threshold_db: -20.0,
            ratio: 1.0 + evenness * 2.0,
            makeup_db: evenness * 5.0,
            max_reduction_db: 18.0,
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
        let target_db = if envelope_db > self.threshold_db {
            ((self.threshold_db - envelope_db) * (1.0 - 1.0 / self.ratio))
                .max(-self.max_reduction_db)
        } else {
            0.0
        };

        let gain_coef = if target_db < self.gain_db {
            self.gain_attack
        } else {
            self.gain_release
        };
        self.gain_db = gain_coef * self.gain_db + (1.0 - gain_coef) * target_db;
        let gain = 10f32.powf((self.gain_db + self.makeup_db) / 20.0);
        input * gain
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain_db = 0.0;
    }
}

fn time_coefficient(milliseconds: f32, sample_rate: f32) -> f32 {
    (-1.0 / (milliseconds * 0.001 * sample_rate)).exp()
}
