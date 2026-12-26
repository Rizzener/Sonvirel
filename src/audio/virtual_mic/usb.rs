//! Full-speed USB Audio Class 1.0, capture only. One fixed 48 kHz clock.
use super::NAME;

// Local software emulation only. FFFF:5356 ("SV") is not a registered USB
// identity and must not be used for hardware or for vendor-specific binding.
pub(super) const VID: u16 = 0xffff;
pub(super) const PID: u16 = 0x5356;
pub(super) const FRAMES: usize = 48;
pub(super) const BYTES: usize = FRAMES * 4;
const RATE: [u8; 3] = [0x80, 0xbb, 0];
const DEVICE: [u8; 18] = [
    18,
    1,
    0x10,
    1,
    0,
    0,
    0,
    64,
    VID as u8,
    (VID >> 8) as u8,
    PID as u8,
    (PID >> 8) as u8,
    0,
    1,
    1,
    2,
    3,
    1,
];
#[rustfmt::skip]
const CONFIG: [u8; 100] = [
    9, 2, 100, 0, 2, 1, 0, 0x80, 25,
    9, 4, 0, 0, 0, 1, 1, 0, 0,             // AudioControl
    9, 0x24, 1, 0, 1, 30, 0, 1, 1,          // AC header, one streaming interface
    // The DSP has already processed the signal. A microphone terminal
    // (0x0201) can trigger a second voice filter on Windows 11.
    12, 0x24, 2, 1, 3, 6, 0, 1, 0, 0, 0, 4, // 0x0603, mono line input
    9, 0x24, 3, 2, 1, 1, 0, 1, 0,           // USB output terminal 2, source 1
    9, 4, 1, 0, 0, 1, 2, 0, 0,              // idle
    9, 4, 1, 1, 1, 1, 2, 0, 0,              // streaming
    7, 0x24, 1, 2, 1, 1, 0,                 // terminal 2, PCM
    11, 0x24, 2, 1, 1, 4, 32, 1, RATE[0], RATE[1], RATE[2],
    9, 5, 0x81, 0x0d, BYTES as u8, 0, 1, 0, 0, // sync IN, one packet per ms
    7, 0x25, 1, 0, 0, 0, 0,
];

fn descriptor(kind: u8, index: u8) -> Option<Vec<u8>> {
    match (kind, index) {
        (1, 0) => Some(DEVICE.to_vec()),
        (2, 0) => Some(CONFIG.to_vec()),
        (3, 0) => Some(vec![4, 3, 9, 4]),
        (3, 1..=4) => {
            let text = ["", "Sonvirel", "Sonvirel USB", "SONVIREL0003", NAME][index as usize];
            let mut s = vec![0, 3];
            s.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            s[0] = s.len() as u8;
            Some(s)
        }
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Device {
    pub streaming: bool,
    configured: bool,
}

impl Device {
    // None means STALL (e.g. unsupported device qualifier on a full speed device).
    pub fn control(&mut self, setup: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        let &[kind, request, lo, hi, index, high, size, upper] = setup else {
            return None;
        };
        let mut reply = match (kind, request) {
            (0x80, 6) => descriptor(hi, lo)?,
            (0x80..=0x82, 0) => vec![0, 0],
            (0, 5) | (2, 1) => vec![],
            (0, 9) if lo <= 1 => {
                self.configured = lo == 1;
                self.streaming = false;
                vec![]
            }
            (0x80, 8) => vec![self.configured as u8],
            (1, 11) if index == 1 && lo <= 1 => {
                self.streaming = lo == 1;
                vec![]
            }
            (1, 11) if index == 0 && lo == 0 => vec![],
            (0x81, 10) if index <= 1 => vec![(index == 1 && self.streaming) as u8],
            (0xa2, 0x81) if hi == 1 && index == 0x81 && high == 0 => RATE.to_vec(),
            (0x22, 1) if hi == 1 && index == 0x81 && data == RATE => vec![],
            _ => return None,
        };
        reply.truncate(u16::from_le_bytes([size, upper]) as usize);
        Some(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptors_match_the_single_pcm_endpoint() {
        let mut d = Device::default();
        assert_eq!(
            d.control(&[128, 6, 0, 2, 0, 0, 9, 0], &[]).unwrap(),
            CONFIG[..9]
        );
        let mut remaining = &CONFIG[..];
        let mut endpoints = 0;
        while !remaining.is_empty() {
            let n = remaining[0] as usize;
            assert!(n >= 2 && n <= remaining.len());
            if remaining[1] == 5 {
                endpoints += 1;
                assert_eq!(&remaining[2..7], &[129, 13, 192, 0, 1]);
            }
            remaining = &remaining[n..];
        }
        assert_eq!(endpoints, 1);
        assert!(d.control(&[128, 6, 0, 6, 0, 0, 10, 0], &[]).is_none());
    }
}
