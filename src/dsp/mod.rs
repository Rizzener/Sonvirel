//! Prototype voice chain. The same `Processor` is intended for live and file paths.

mod biquad;
mod compressor;
mod deesser;
mod expander;
mod limiter;
mod voice;
pub use voice::{BANDS, Preset, Voice};

use anyhow::{Result, bail};
use clap::ValueEnum;

pub use biquad::Biquad;
use compressor::Compressor;
use deesser::Deesser;
use expander::Expander;
use limiter::Limiter;

use crate::audio::wave::INTERNAL_RATE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Mode {
    /// Bit-transparent mono pass-through (baseline for routing and latency tests).
    Raw,
    /// High-pass, soft expander, tone, compressor, de-esser, limiter.
    Filters,
    /// RNNoise cleanup followed by the same post chain.
    Rnnoise,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Raw => "прямая передача",
            Self::Filters => "фильтры",
            Self::Rnnoise => "RNNoise",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Parameters {
    /// Suppression depth, 0.0..1.0.
    pub cleanup: f32,
    /// Low-shelf tone control, -1.0..1.0.
    pub warmth: f32,
    /// De-esser strength, 0.0..1.0.
    pub softness: f32,
    /// Compressor amount, 0.0..1.0.
    pub evenness: f32,
    /// Output gain in dB.
    pub volume_db: f32,
    pub voice: Voice,
}

impl Default for Parameters {
    fn default() -> Self {
        Self {
            cleanup: 1.0,
            warmth: 0.32,
            softness: 0.5,
            evenness: 0.5,
            volume_db: 0.0,
            voice: Voice::default(),
        }
    }
}

impl Parameters {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.cleanup) {
            bail!("cleanup должен быть в диапазоне 0..1");
        }
        if !(-1.0..=1.0).contains(&self.warmth) {
            bail!("warmth должен быть в диапазоне -1..1");
        }
        if !(0.0..=1.0).contains(&self.softness) {
            bail!("softness должен быть в диапазоне 0..1");
        }
        if !(0.0..=1.0).contains(&self.evenness) {
            bail!("evenness должен быть в диапазоне 0..1");
        }
        if !(-24.0..=24.0).contains(&self.volume_db) {
            bail!("volume-db должен быть в диапазоне -24..24");
        }
        self.voice.validate()
    }
}

pub struct Processor {
    mode: Mode,
    params: Parameters,
    pub(crate) voice: voice::VoiceStage,
    input_hp: Biquad,
    tone_low: Biquad,
    tone_presence: Biquad,
    expander: Expander,
    compressor: Compressor,
    deesser: Deesser,
    limiter: Limiter,
    output_gain: f32,
    #[cfg(feature = "rnnoise")]
    denoiser: Option<Box<nnnoiseless::DenoiseState<'static>>>,
    #[cfg(feature = "rnnoise")]
    nn_input: [f32; 480],
    #[cfg(feature = "rnnoise")]
    nn_dry: [f32; 480],
    #[cfg(feature = "rnnoise")]
    nn_pos: usize,
}

impl Processor {
    pub fn new(mode: Mode, params: Parameters, sample_rate: u32) -> Result<Self> {
        params.validate()?;
        if sample_rate != INTERNAL_RATE {
            bail!("ядро обработки принимает только 48 кГц");
        }
        let sr = sample_rate as f32;
        let mut processor = Self {
            mode,
            params,
            voice: voice::VoiceStage::new(params.voice),
            input_hp: Biquad::highpass(70.0, 0.707, sr),
            tone_low: Biquad::low_shelf(150.0, params.warmth * 3.0, 0.8, sr),
            tone_presence: Biquad::peaking(3_000.0, 1.0, 0.9, sr),
            expander: Expander::new(sr, params.cleanup),
            compressor: Compressor::new(sr, params.evenness),
            deesser: Deesser::new(sr, params.softness),
            limiter: Limiter::new(sr),
            output_gain: 10f32.powf(params.volume_db / 20.0),
            #[cfg(feature = "rnnoise")]
            denoiser: None,
            #[cfg(feature = "rnnoise")]
            nn_input: [0.0; 480],
            #[cfg(feature = "rnnoise")]
            nn_dry: [0.0; 480],
            #[cfg(feature = "rnnoise")]
            nn_pos: 0,
        };

        #[cfg(feature = "rnnoise")]
        if mode == Mode::Rnnoise {
            let mut denoiser = nnnoiseless::DenoiseState::new();
            // The first RNNoise frame contains fade-in artefacts. Warm the model
            // outside the audio callback with silence.
            let silence = [0.0f32; 480];
            let mut out = [0.0f32; 480];
            for _ in 0..4 {
                denoiser.process_frame(&mut out, &silence);
            }
            processor.denoiser = Some(denoiser);
        }

        Ok(processor)
    }

    pub fn reset(&mut self) {
        self.voice.reset();
        self.input_hp.reset();
        self.tone_low.reset();
        self.tone_presence.reset();
        self.expander.reset();
        self.compressor.reset();
        self.deesser.reset();
        self.limiter.reset();
        #[cfg(feature = "rnnoise")]
        {
            self.nn_pos = 0;
            self.nn_input.fill(0.0);
            self.nn_dry.fill(0.0);
        }
    }

    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        match self.mode {
            Mode::Raw => output.extend(input.iter().map(|s| s.clamp(-1.0, 1.0))),
            Mode::Filters => {
                output.reserve(input.len());
                for &sample in input {
                    let x = self.input_hp.process(sample);
                    let x = self.expander.process(x);
                    let x = self.tone_low.process(x);
                    let x = self.tone_presence.process(x);
                    let x = self.voice.process(x);
                    let x = self.compressor.process(x);
                    let x = self.deesser.process(x);
                    output.push(self.limiter.process(x * self.output_gain));
                }
            }
            Mode::Rnnoise => {
                #[cfg(feature = "rnnoise")]
                self.process_rnnoise(input, output);
                #[cfg(not(feature = "rnnoise"))]
                unreachable!("RNNoise недоступен без feature rnnoise");
            }
        }
    }

    #[cfg(feature = "rnnoise")]
    fn process_rnnoise(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.reserve(input.len());
        for &sample in input {
            let dry = self.input_hp.process(sample);
            self.nn_input[self.nn_pos] = (dry * 32768.0).clamp(-32768.0, 32767.0);
            self.nn_dry[self.nn_pos] = dry;
            self.nn_pos += 1;
            if self.nn_pos == 480 {
                self.nn_pos = 0;
                let mut wet = [0.0f32; 480];
                if let Some(denoiser) = self.denoiser.as_mut() {
                    denoiser.process_frame(&mut wet, &self.nn_input);
                }
                for (i, wet_sample) in wet.iter().enumerate() {
                    let wet_sample = (wet_sample / 32768.0).clamp(-1.0, 1.0);
                    let dry_sample = self.nn_dry[i];
                    let mixed = dry_sample + (wet_sample - dry_sample) * self.params.cleanup;
                    let x = self.expander.process(mixed);
                    let x = self.tone_low.process(x);
                    let x = self.tone_presence.process(x);
                    let x = self.voice.process(x);
                    let x = self.compressor.process(x);
                    let x = self.deesser.process(x);
                    output.push(self.limiter.process(x * self.output_gain));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(processor: &mut Processor, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        processor.process(input, &mut out);
        out
    }

    #[test]
    fn smaller_device_packets_do_not_change_voice_processing() {
        let input: Vec<f32> = (0..9600).map(|i| 0.3 * (i as f32 * 0.07).sin()).collect();
        let params = Parameters {
            voice: Preset::Deep.settings(),
            ..Parameters::default()
        };
        for mode in [
            Mode::Raw,
            Mode::Filters,
            #[cfg(feature = "rnnoise")]
            Mode::Rnnoise,
        ] {
            let process = |size| {
                let mut processor = Processor::new(mode, params, INTERNAL_RATE).unwrap();
                input
                    .chunks(size)
                    .flat_map(|chunk| render(&mut processor, chunk))
                    .collect::<Vec<_>>()
            };
            let baseline = process(480);
            assert_eq!(baseline.len(), input.len());
            assert!(baseline == process(128), "{mode:?}");
        }
    }

    #[test]
    fn raw_is_transparent() {
        let mut processor =
            Processor::new(Mode::Raw, Parameters::default(), INTERNAL_RATE).unwrap();
        let input = [0.0, 0.1, -0.2, 0.9];
        assert_eq!(render(&mut processor, &input), input);
    }

    #[test]
    fn filters_never_emit_non_finite_or_clip() {
        let mut processor =
            Processor::new(Mode::Filters, Parameters::default(), INTERNAL_RATE).unwrap();
        let input: Vec<f32> = (0..48_000)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 1.7
            })
            .collect();
        let out = render(&mut processor, &input);
        assert_eq!(out.len(), input.len());
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(
            out.iter()
                .all(|s| s.abs() <= 10f32.powf(-1.0 / 20.0) + 1e-5)
        );
    }

    #[test]
    fn highpass_reduces_dc_and_rumble() {
        let sr = 48_000.0;
        let mut hp = Biquad::highpass(70.0, 0.707, sr);
        let mut out = Vec::new();
        for i in 0..48_000 {
            let t = i as f32 / sr;
            let rumble = (2.0 * std::f32::consts::PI * 30.0 * t).sin();
            out.push(hp.process(rumble));
        }
        let tail = &out[24_000..];
        let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(rms < 0.15, "30 Hz rms after high-pass = {rms}");
        assert!(out.iter().all(|s| s.is_finite()));
    }
}
