//! Enco Free4 Dynaudio ANC. Select this mapping only for a verified product.
//! https://github.com/biu-ykxl/oppo-enco-controller/blob/4cfd9767cdf9adfdd30de1f3fefed54d248e3226/docs/VERIFIED.md

use super::{Frame, request};

/// The discriminants are bit indices in the device's little-endian mode mask.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[repr(u8)]
pub enum AncMode {
    Off = 3,
    Deep = 4,
    Medium = 5,
    Light = 6,
    Smart = 7,
    Transparency = 8,
    Adaptive = 11,
}

impl AncMode {
    pub fn from_index(index: u8) -> Option<Self> {
        match index {
            3 => Some(Self::Off),
            4 => Some(Self::Deep),
            5 => Some(Self::Medium),
            6 => Some(Self::Light),
            7 => Some(Self::Smart),
            8 => Some(Self::Transparency),
            11 => Some(Self::Adaptive),
            _ => None,
        }
    }
}

pub fn anc_request(seq: u8) -> Vec<u8> {
    request(0x010c, seq, &[1, 1])
}

/// Confirm a write with a fresh read. A 0x8404 acknowledgement alone
/// does not show which mode the earbuds actually applied.
pub fn anc_set_request(seq: u8, mode: AncMode) -> Vec<u8> {
    let [lo, hi] = (1u16 << mode as u8).to_le_bytes();
    if hi == 0 {
        request(0x0404, seq, &[1, 1, lo])
    } else {
        request(0x0404, seq, &[1, 1, lo, hi])
    }
}

pub fn anc_mode(frame: &Frame) -> Option<AncMode> {
    let mask = match (frame.cmd, frame.payload.as_slice()) {
        (0x810c, &[0, 1, 1, lo]) | (0x0204, &[3, 1, 1, lo]) => u16::from(lo),
        (0x810c, &[0, 1, 1, lo, hi]) | (0x0204, &[3, 1, 1, lo, hi]) => u16::from_le_bytes([lo, hi]),
        _ => return None,
    };
    if !mask.is_power_of_two() {
        return None;
    }
    AncMode::from_index(mask.trailing_zeros() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(cmd: u16, payload: &[u8]) -> Frame {
        Frame {
            cmd,
            seq: 0x2a,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn free4_anc_writes_minimal_masks_and_reads_padded_replies() {
        use AncMode::*;
        assert_eq!(anc_request(0x2a), [0xaa, 9, 0, 0, 12, 1, 0x2a, 2, 0, 1, 1]);
        for (mode, index, lo, hi) in [
            (Off, 3, 0x08, 0),
            (Deep, 4, 0x10, 0),
            (Medium, 5, 0x20, 0),
            (Light, 6, 0x40, 0),
            (Smart, 7, 0x80, 0),
            (Transparency, 8, 0, 1),
            (Adaptive, 11, 0, 8),
        ] {
            assert_eq!(AncMode::from_index(index), Some(mode));
            let bytes = anc_set_request(0x2a, mode);
            if hi == 0 {
                assert_eq!(bytes, [0xaa, 10, 0, 0, 4, 4, 0x2a, 3, 0, 1, 1, lo]);
            } else {
                assert_eq!(bytes, [0xaa, 11, 0, 0, 4, 4, 0x2a, 4, 0, 1, 1, lo, hi]);
            }
            for (cmd, prefix) in [(0x810c, 0), (0x0204, 3)] {
                let reply = [prefix, 1, 1, lo, hi];
                assert_eq!(anc_mode(&frame(cmd, &reply)), Some(mode));
                if hi == 0 {
                    assert_eq!(anc_mode(&frame(cmd, &reply[..4])), Some(mode));
                }
            }
        }
    }

    #[test]
    fn anc_rejects_acks_errors_wrong_subtypes_and_ambiguous_modes() {
        for (cmd, payload) in [
            (0x8404, &[0][..]),
            (0x8404, &[0, 1, 1, 0x20]),
            (0x810c, &[1, 1, 1, 0x20]),
            (0x810c, &[0, 3, 1, 0x20]),
            (0x810c, &[0, 1, 2, 0x20]),
            (0x0204, &[2, 1, 1, 0x20]),
            (0x0204, &[3, 1, 2, 0x20]),
            (0x810c, &[0, 1, 1]),
            (0x810c, &[0, 1, 1, 0x20, 0, 0]),
            (0x0204, &[3, 1, 1, 0, 0]),
            (0x810c, &[0, 1, 1, 1]),
            (0x810c, &[0, 1, 1, 0, 2]),
            (0x810c, &[0, 1, 1, 0x30]),
            (0x0204, &[3, 1, 1, 0x20, 1]),
        ] {
            assert_eq!(anc_mode(&frame(cmd, payload)), None, "{payload:?}");
        }
        assert_eq!(AncMode::from_index(255), None);
    }
}
