use std::mem::size_of;

use anyhow::{Result, bail};
use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};
use windows::core::GUID;

pub const INTERNAL_RATE: u32 = 48_000;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;

const SUBTYPE_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00aa_0038_9b71);
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelMode {
    Mix,
    Left,
    Right,
}

impl ChannelMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mix => "микс",
            Self::Left => "левый",
            Self::Right => "правый",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Level {
    pub rms: f32,
    pub peak: f32,
}

impl Level {
    pub fn add(&mut self, sample: f32) {
        self.rms += sample * sample;
        self.peak = self.peak.max(sample.abs());
    }

    pub fn finish(self, frames: usize) -> Self {
        if frames == 0 {
            return self;
        }
        Self {
            rms: (self.rms / frames as f32).sqrt(),
            peak: self.peak,
        }
    }
}

#[repr(C, align(4))]
#[derive(Clone, Copy)]
struct AlignedBytes([u8; 64]);

/// Owned copy of a `WAVEFORMATEX`/`WAVEFORMATEXTENSIBLE` structure.
///
/// The exact bytes returned by WASAPI are kept so the same description can be passed
/// back to `IAudioClient::Initialize` without reinterpreting the format.
#[derive(Clone)]
pub struct WaveFormat {
    raw: AlignedBytes,
    raw_len: usize,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub valid_bits: u16,
    pub block_align: u16,
    pub is_float: bool,
}

impl std::fmt::Debug for WaveFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaveFormat")
            .field("sample_rate", &self.sample_rate)
            .field("channels", &self.channels)
            .field("bits_per_sample", &self.bits_per_sample)
            .field("valid_bits", &self.valid_bits)
            .field("block_align", &self.block_align)
            .field("is_float", &self.is_float)
            .finish()
    }
}

impl WaveFormat {
    /// # Safety
    /// `ptr` must point to a valid WAVEFORMATEX (or WAVEFORMATEXTENSIBLE) structure
    /// that remains readable for the duration of this call.
    pub unsafe fn copy_from_ptr(ptr: *const WAVEFORMATEX) -> Result<Self> {
        if ptr.is_null() {
            bail!("WASAPI вернул пустой указатель на формат");
        }
        // WAVEFORMATEX is packed. Copy the fields once instead of taking references
        // into the packed structure.
        let base = unsafe { ptr.read_unaligned() };
        let format_tag = base.wFormatTag;
        let channels = base.nChannels;
        let sample_rate = base.nSamplesPerSec;
        let block_align = base.nBlockAlign;
        let bits_per_sample = base.wBitsPerSample;
        let cb_size = base.cbSize;

        if channels == 0 || sample_rate == 0 || block_align == 0 {
            bail!("WASAPI вернул некорректный формат: пустые каналы/частота/блок");
        }

        let base_len = size_of::<WAVEFORMATEX>();
        let total_len = base_len + cb_size as usize;
        if total_len > 64 {
            bail!("неподдерживаемый размер WAVEFORMATEX: {total_len} байт");
        }

        let mut raw = AlignedBytes([0; 64]);
        unsafe {
            std::ptr::copy_nonoverlapping(ptr as *const u8, raw.0.as_mut_ptr(), total_len);
        }

        let mut is_float = false;
        let mut valid_bits = bits_per_sample;

        match format_tag {
            WAVE_FORMAT_IEEE_FLOAT => is_float = true,
            WAVE_FORMAT_PCM => {}
            WAVE_FORMAT_EXTENSIBLE => {
                if cb_size < 22 || total_len < size_of::<WAVEFORMATEXTENSIBLE>() {
                    bail!("WAVEFORMATEXTENSIBLE слишком короткий");
                }
                let ext = unsafe { (ptr as *const WAVEFORMATEXTENSIBLE).read_unaligned() };
                let ext_valid = unsafe { ext.Samples.wValidBitsPerSample };
                valid_bits = if ext_valid == 0 {
                    bits_per_sample
                } else {
                    ext_valid
                };
                let subformat = ext.SubFormat;
                if subformat == SUBTYPE_FLOAT {
                    is_float = true;
                } else if subformat == SUBTYPE_PCM {
                    is_float = false;
                } else {
                    bail!("неподдерживаемый подформат WAVEFORMATEXTENSIBLE");
                }
            }
            other => bail!("неподдерживаемый тег формата WAVEFORMATEX: {other:#06x}"),
        }

        if is_float && bits_per_sample != 32 {
            bail!("поддерживается только 32-битный float, получено {bits_per_sample}");
        }
        if !is_float && !matches!(bits_per_sample, 8 | 16 | 24 | 32) {
            bail!("поддерживается PCM 8/16/24/32, получено {bits_per_sample}");
        }
        if valid_bits == 0 || valid_bits > bits_per_sample {
            bail!("некорректная разрядность значащих бит: {valid_bits}");
        }

        let bytes_per_frame = block_align as usize;
        let bytes_per_sample = bytes_per_frame / channels as usize;
        if bytes_per_sample == 0 {
            bail!("некорректный blockAlign={block_align}");
        }

        Ok(Self {
            raw,
            raw_len: total_len,
            sample_rate,
            channels,
            bits_per_sample,
            valid_bits,
            block_align,
            is_float,
        })
    }

    pub fn as_ptr(&self) -> *const WAVEFORMATEX {
        debug_assert!(self.raw_len >= size_of::<WAVEFORMATEX>());
        self.raw.0.as_ptr() as *const WAVEFORMATEX
    }

    pub fn bytes_per_frame(&self) -> usize {
        self.block_align as usize
    }

    pub fn bytes_per_sample(&self) -> usize {
        self.block_align as usize / self.channels as usize
    }

    pub fn summary(&self) -> String {
        let kind = if self.is_float { "float" } else { "PCM" };
        let bits = if self.valid_bits == self.bits_per_sample {
            format!("{}", self.bits_per_sample)
        } else {
            format!("{}/{}", self.valid_bits, self.bits_per_sample)
        };
        format!(
            "{} Гц, {} кан., {} бит {}",
            self.sample_rate, self.channels, bits, kind
        )
    }

    /// Convert one interleaved packet into mono f32.
    ///
    /// The output is appended to `out`; it is never reallocated if enough capacity was
    /// reserved by the caller. `frames` is the number of frames reported by WASAPI.
    pub fn append_mono(
        &self,
        data: &[u8],
        frames: usize,
        mode: ChannelMode,
        out: &mut Vec<f32>,
        level: &mut Level,
    ) -> Result<()> {
        let frame_bytes = self.bytes_per_frame();
        let needed = frame_bytes
            .checked_mul(frames)
            .ok_or_else(|| anyhow::anyhow!("слишком большой аудиопакет"))?;
        if data.len() < needed {
            bail!("короткий аудиопакет: {} байт, нужно {needed}", data.len());
        }
        out.reserve(frames);

        for frame in 0..frames {
            let base = frame * frame_bytes;
            let sample = match (mode, self.channels) {
                (_, 1) => self.read_sample(data, base)?,
                (ChannelMode::Left, _) => self.read_sample(data, base)?,
                (ChannelMode::Right, _) => {
                    self.read_sample(data, base + self.bytes_per_sample())?
                }
                (ChannelMode::Mix, channels) => {
                    let mut sum = 0.0;
                    for ch in 0..channels as usize {
                        sum += self.read_sample(data, base + ch * self.bytes_per_sample())?;
                    }
                    sum / channels as f32
                }
            };
            level.add(sample);
            out.push(sample);
        }
        Ok(())
    }

    fn read_sample(&self, data: &[u8], offset: usize) -> Result<f32> {
        let bytes = self.bytes_per_sample();
        if self.is_float {
            let raw = u32::from_le_bytes(
                data.get(offset..offset + 4)
                    .ok_or_else(|| anyhow::anyhow!("выход за границу float-пакета"))?
                    .try_into()
                    .unwrap(),
            );
            let value = f32::from_bits(raw);
            return Ok(if value.is_finite() { value } else { 0.0 });
        }

        let sample = match bytes {
            1 => {
                let v = data[offset] as i32;
                (v - 128) as f32 / 128.0
            }
            2 => {
                let v = i16::from_le_bytes(data[offset..offset + 2].try_into().unwrap()) as i32;
                scale_pcm(v, 16, self.valid_bits)
            }
            3 => {
                let b0 = data[offset] as u32;
                let b1 = data[offset + 1] as u32;
                let b2 = data[offset + 2] as u32;
                let raw = (b0 | (b1 << 8) | (b2 << 16)) as i32;
                let signed = (raw << 8) >> 8;
                scale_pcm(signed, 24, self.valid_bits)
            }
            4 => {
                let v = i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
                scale_pcm(v, 32, self.valid_bits)
            }
            _ => bail!("неподдерживаемая ширина отсчёта: {bytes} байт"),
        };
        Ok(sample)
    }

    /// Write mono f32 frames as interleaved device-format bytes.
    ///
    /// `out` must contain at least `frames * block_align` bytes.
    pub fn write_mono(&self, samples: &[f32], frames: usize, out: &mut [u8]) {
        let frame_bytes = self.bytes_per_frame();
        let sample_bytes = self.bytes_per_sample();
        debug_assert!(out.len() >= frames * frame_bytes);
        debug_assert!(samples.len() >= frames);

        for (frame, sample) in samples.iter().enumerate().take(frames) {
            for ch in 0..self.channels as usize {
                let offset = frame * frame_bytes + ch * sample_bytes;
                self.write_sample(*sample, out, offset);
            }
        }
    }

    fn write_sample(&self, sample: f32, out: &mut [u8], offset: usize) {
        if self.is_float {
            let bits = sample.to_bits();
            out[offset..offset + 4].copy_from_slice(&bits.to_le_bytes());
            return;
        }
        match self.bytes_per_sample() {
            1 => {
                let v = ((sample.clamp(-1.0, 1.0) * 127.0).round() as i32 + 128) as u8;
                out[offset] = v;
            }
            2 => {
                let v = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                out[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
            }
            3 => {
                let v = (sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
                let bytes = v.to_le_bytes();
                out[offset..offset + 3].copy_from_slice(&bytes[..3]);
            }
            4 => {
                let scale = (1_i64 << (self.valid_bits - 1)) as f32;
                let v = (sample.clamp(-1.0, 1.0) * scale).round() as i32;
                let aligned = v << (32 - self.valid_bits);
                out[offset..offset + 4].copy_from_slice(&aligned.to_le_bytes());
            }
            _ => unreachable!(),
        }
    }

    /// Decode one channel for analysis. Used by the probe command.
    pub fn read_channel(&self, data: &[u8], frame: usize, channel: usize) -> Result<f32> {
        if channel >= self.channels as usize {
            bail!("канал {channel} вне диапазона");
        }
        self.read_sample(
            data,
            frame * self.bytes_per_frame() + channel * self.bytes_per_sample(),
        )
    }
}

fn scale_pcm(raw: i32, container_bits: u16, valid_bits: u16) -> f32 {
    debug_assert!(valid_bits <= container_bits);
    let shift = container_bits - valid_bits;
    let scaled = raw >> shift;
    scaled as f32 / (1_i64 << (valid_bits - 1)) as f32
}

pub fn dbfs(value: f32) -> f32 {
    if value <= 1e-9 {
        -120.0
    } else {
        20.0 * value.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_scaling_hits_full_scale() {
        assert!((scale_pcm(32767, 16, 16) - 0.999_969_5).abs() < 1e-6);
        assert!((scale_pcm(-32768, 16, 16) + 1.0).abs() < 1e-6);
        assert!((scale_pcm(8_388_607, 24, 24) - 0.999_999_94).abs() < 1e-6);
        // 24 valid bits left-aligned inside a 32-bit container.
        assert!((scale_pcm(0x7fffff00u32 as i32, 32, 24) - 0.999_999_94).abs() < 1e-6);
    }
}
