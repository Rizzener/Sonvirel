//! Graphic EQ and optional voice effects at the engine's fixed 48 kHz rate.
use super::{Biquad, INTERNAL_RATE};
use anyhow::{Result, ensure};
use clap::ValueEnum;

pub const BANDS: [u32; 10] = [63, 125, 250, 500, 1000, 2000, 3000, 4000, 8000, 16000];
const RATE: f32 = INTERNAL_RATE as f32;
const WINDOW: usize = 1920; // 40 ms
const FADE: usize = 480;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voice {
    pub eq: [f32; 10],
    pub pitch: i8,
    pub robot: bool,
}

impl Voice {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.eq.iter().all(|v| (-12.0..=12.0).contains(v)),
            "Нужно 10 значений EQ от −12 до +12 дБ"
        );
        ensure!(
            (-12..=12).contains(&self.pitch),
            "Высота голоса должна быть в диапазоне −12..12 полутонов"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum Preset {
    #[default]
    Flat,
    Podcast,
    Clarity,
    Warm,
    Radio,
    Deep,
    Helium,
    Robot,
}

impl Preset {
    pub fn settings(self) -> Voice {
        use Preset::*;
        let (eq, pitch) = match self {
            Flat => ([0; 10], 0),
            Podcast => ([-4, 2, 1, -2, 0, 2, 1, 0, 1, 0], 0),
            Clarity => ([-6, -3, -2, -1, 1, 2, 2, 1, 2, 1], 0),
            Warm => ([-2, 3, 2, 0, 0, -1, -1, -1, -2, -2], 0),
            Radio => ([-12, -10, -5, 2, 4, 3, 0, -6, -12, -12], 0),
            Deep => ([0, 3, 1, -1, 0, 1, 0, 0, -2, -3], -4),
            Helium => ([-6, -4, -2, 0, 2, 2, 0, 1, 0, 0], 6),
            Robot => ([-4, -2, 0, 2, 1, 1, 0, 0, -3, -4], 0),
        };
        Voice {
            eq: eq.map(|v| v as f32),
            pitch,
            robot: matches!(self, Robot),
        }
    }
}

struct History {
    samples: [f32; WINDOW + 2],
    cursor: usize,
}

impl History {
    fn read(&self, phase: f32) -> f32 {
        let delay = phase * WINDOW as f32;
        let n = self.samples.len();
        let i = (self.cursor + n - delay as usize) % n;
        let a = self.samples[i];
        a + (self.samples[(i + n - 1) % n] - a) * delay.fract()
    }
}

struct Bank {
    voice: Voice,
    filters: [Option<Biquad>; 10],
    phase: f32,
    step: f32,
}

impl Bank {
    fn new(voice: Voice) -> Self {
        let filters = std::array::from_fn(|i| {
            let gain = voice.eq[i];
            let q = match BANDS[i] {
                2000 | 4000 => 2.0,
                3000 => 3.0,
                _ => 1.4,
            };
            (gain != 0.0).then(|| Biquad::peaking(BANDS[i] as f32, gain, q, RATE))
        });
        Self {
            voice,
            filters,
            phase: 0.0,
            step: (1.0 - 2f32.powf(voice.pitch as f32 / 12.0)) / WINDOW as f32,
        }
    }

    fn process(&mut self, history: &History, carrier: f32) -> f32 {
        let mut x = history.samples[history.cursor];
        if self.voice.pitch != 0 {
            // Two variable delay taps. Each tap is silent as it wraps.
            let p = self.phase;
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * p).cos();
            x = history.read(p) * w + history.read((p + 0.5).fract()) * (1.0 - w);
            self.phase = (p + self.step).rem_euclid(1.0);
        }
        if self.voice.robot {
            x *= carrier;
        }
        for filter in self.filters.iter_mut().flatten() {
            x = filter.process(x);
        }
        x
    }
}

pub(crate) struct VoiceStage {
    history: Box<History>,
    current: Bank,
    next: Option<Bank>,
    fade: usize,
}

impl VoiceStage {
    pub fn new(voice: Voice) -> Self {
        Self {
            history: Box::new(History {
                samples: [0.0; WINDOW + 2],
                cursor: 0,
            }),
            current: Bank::new(voice),
            next: None,
            fade: 0,
        }
    }

    pub fn reset(&mut self) {
        self.history.samples.fill(0.0);
        self.history.cursor = 0;
        let target = self.next.take().map_or(self.current.voice, |b| b.voice);
        self.current = Bank::new(target);
    }

    pub fn ready(&self) -> bool {
        self.next.is_none()
    }

    pub fn change(&mut self, voice: Voice) {
        if self.current.voice != voice {
            let mut next = Bank::new(voice);
            next.phase = self.current.phase;
            self.next = Some(next);
            self.fade = 0;
        }
    }

    pub fn process(&mut self, sample: f32) -> f32 {
        let h = &mut self.history;
        h.cursor = (h.cursor + 1) % h.samples.len();
        h.samples[h.cursor] = sample;
        // Four complete cycles per ring keep the carrier continuous across wraps.
        let carrier =
            if self.current.voice.robot || self.next.as_ref().is_some_and(|b| b.voice.robot) {
                (std::f32::consts::TAU * 4.0 * h.cursor as f32 / h.samples.len() as f32).sin()
            } else {
                1.0
            };
        let x = self.current.process(h, carrier);
        if let Some(next) = &mut self.next {
            let y = next.process(h, carrier);
            self.fade += 1;
            let mix = self.fade as f32 / FADE as f32;
            if self.fade == FADE {
                self.current = self.next.take().unwrap();
            }
            return x + (y - x) * mix;
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(i: usize, hz: u32) -> f32 {
        (std::f32::consts::TAU * hz as f32 * i as f32 / RATE).sin()
    }

    #[test]
    fn each_band_reaches_requested_gain_at_its_center() {
        for (i, hz) in BANDS.into_iter().enumerate() {
            for gain in [-6.0, 6.0] {
                let mut voice = Voice::default();
                voice.eq[i] = gain;
                let mut stage = VoiceStage::new(voice);
                let energy = (0..24000)
                    .map(|t| stage.process(sine(t, hz)))
                    .skip(12000)
                    .map(|x| x * x)
                    .sum::<f32>();
                let measured = 10.0 * (energy / 6000.0).log10();
                assert!((measured - gain).abs() < 0.1, "{hz} Hz: {measured} dB");
            }
        }
    }

    #[test]
    fn pitch_moves_a_400_hz_tone_by_an_octave() {
        for (pitch, hz) in [(-12, 200), (0, 400), (12, 800)] {
            let mut stage = VoiceStage::new(Voice {
                pitch,
                ..Voice::default()
            });
            let output: Vec<_> = (0..52800)
                .map(|t| stage.process(sine(t, 400)))
                .skip(4800)
                .collect();
            let cycles = output
                .windows(2)
                .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
                .count();
            assert!(cycles.abs_diff(hz) <= 1, "{pitch}: {cycles}");
        }
    }

    #[test]
    fn reset_discards_old_samples_even_during_a_preset_change() {
        let mut stage = VoiceStage::new(Voice::default());
        for i in 0..WINDOW {
            assert_eq!(stage.process(sine(i, 440)), sine(i, 440));
        }
        stage.change(Preset::Deep.settings());
        stage.process(0.7);
        assert!(!stage.ready());
        stage.reset();
        assert!(stage.ready());
        assert_eq!(stage.current.voice, Preset::Deep.settings());
        for _ in 0..WINDOW * 2 {
            assert_eq!(stage.process(0.0), 0.0);
        }
    }

    #[test]
    fn presets_fade_and_stay_finite() {
        let mut stage = VoiceStage::new(Voice::default());
        for &preset in Preset::value_variants() {
            let voice = preset.settings();
            voice.validate().unwrap();
            stage.change(voice);
            for t in 0..4800 {
                assert!(stage.process(sine(t, 220)).is_finite());
            }
            assert!(stage.ready());
            assert_eq!(stage.current.voice, voice);
        }
    }

    #[test]
    fn rejects_invalid_voice_settings() {
        for gain in [f32::NAN, f32::INFINITY, -12.1, 13.0] {
            assert!(
                Voice {
                    eq: [gain; 10],
                    ..Voice::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Voice {
                pitch: -13,
                ..Voice::default()
            }
            .validate()
            .is_err()
        );
    }
}
