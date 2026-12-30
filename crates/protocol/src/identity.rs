//! OPOv1 product and color queries.
//! https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/docs/OPPO-PROTOCOL.md#L446-L484
use super::{Frame, request};

pub fn product_request(seq: u8) -> Vec<u8> {
    request(0x0103, seq, &[])
}

/// Audio controls require the exact product reply verified for those devices.
pub fn product_id(frame: &Frame) -> Option<u32> {
    match (frame.cmd, frame.payload.as_slice()) {
        (0x8103, &[0, lo, mid, hi]) => Some(u32::from_le_bytes([lo, mid, hi, 0])),
        _ => None,
    }
}

/// Some models (e.g. realme Buds T200) append three varying bytes. Accept
/// this variant for display only. None of the trailing bytes identify color.
pub fn artwork_product_id(frame: &Frame) -> Option<u32> {
    match (frame.cmd, frame.payload.as_slice()) {
        (0x8103, &[0, lo, mid, hi, _, _, _]) => Some(u32::from_le_bytes([lo, mid, hi, 0])),
        _ => product_id(frame),
    }
}

pub fn color_request(seq: u8) -> Vec<u8> {
    request(0x010b, seq, &[])
}

pub fn color_id(frame: &Frame) -> Option<u8> {
    match (frame.cmd, frame.payload.as_slice()) {
        (0x810b, &[0, id]) => Some(id),
        _ => None,
    }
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
    fn product_query_and_strict_little_endian_reply() {
        assert_eq!(product_request(0x2a), [0xaa, 7, 0, 0, 3, 1, 0x2a, 0, 0]);
        let reply = [0, 0x10, 0xc0, 6];
        assert_eq!(product_id(&frame(0x8103, &reply)), Some(0x06c010));
        assert_eq!(artwork_product_id(&frame(0x8103, &reply)), Some(0x06c010));
        assert_eq!(product_id(&frame(0x0103, &reply)), None);
        for invalid in [&[1, 0x10, 0xc0, 6][..], &reply[..3], &[0, 0x10, 0xc0, 6, 0]] {
            assert_eq!(product_id(&frame(0x8103, invalid)), None);
            assert_eq!(artwork_product_id(&frame(0x8103, invalid)), None);
        }
    }

    #[test]
    fn extended_product_reply_is_for_display_only() {
        let extended = frame(0x8103, &[0, 0x10, 0xc0, 6, 0x20, 0x45, 4]);
        assert_eq!(artwork_product_id(&extended), Some(0x06c010));
        assert_eq!(product_id(&extended), None);
        assert_eq!(color_id(&extended), None);
    }

    #[test]
    fn color_query_uses_the_full_unsigned_byte() {
        assert_eq!(color_request(0x2a), [0xaa, 7, 0, 0, 0x0b, 1, 0x2a, 0, 0]);
        for id in [0, 1, 3, 0xff] {
            assert_eq!(color_id(&frame(0x810b, &[0, id])), Some(id));
        }
        for invalid in [&[][..], &[0], &[1, 3], &[0, 3, 1]] {
            assert_eq!(color_id(&frame(0x810b, invalid)), None);
        }
        assert_eq!(color_id(&frame(0x010b, &[0, 3])), None);
    }
}
