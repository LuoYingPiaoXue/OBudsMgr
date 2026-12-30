//! OPOv1 control messages carried on a Bluetooth byte stream.
//! Keep one decoder per connection. No Bluetooth or platform dependencies.

#![forbid(unsafe_code)]

mod anc;
pub use anc::{AncMode, anc_mode, anc_request, anc_set_request};

mod identity;
pub use identity::{artwork_product_id, color_id, color_request, product_id, product_request};

mod eq;
mod find;
pub use find::{FindTarget, find_ack, find_request, find_target};
mod gestures;
mod more;
pub use eq::{
    EqProfile, eq_preset, eq_request, eq_set_request, firmware_request, firmware_version,
};
pub use gestures::{
    GestureChange, GestureMap, gesture_map, gesture_request, gesture_set_request, hold_cycle,
    hold_cycle_request,
};
pub use more::{DualDevice, Feature, MoreChange, MoreQuery, MoreSettings, more_push};

const SYNC: u8 = 0xaa;
// This client only handles control traffic. Bound both a wire packet and a
// reassembled message, independently of any lengths advertised by a peer.
const MAX_BODY: usize = 4096;
const HEADER: usize = 7; // control, reserved, command, sequence, payload size

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub cmd: u16,
    pub seq: u8,
    pub payload: Vec<u8>,
}

/// Encode a single, unfragmented request. Payloads over 4089 bytes are
/// outside this client's control-message limit and return an empty vector.
pub fn request(cmd: u16, seq: u8, payload: &[u8]) -> Vec<u8> {
    if payload.len() > MAX_BODY - HEADER {
        return Vec::new();
    }
    let size = payload.len() + HEADER;
    let mut packet = Vec::with_capacity(size + 3);
    packet.push(SYNC);
    // Unsigned LEB128. Our size limit fits in two groups of seven bits.
    if size < 128 {
        packet.push(size as u8);
    } else {
        packet.push(size as u8 | 0x80);
        packet.push((size >> 7) as u8);
    }
    packet.extend([0, 0]);
    packet.extend(cmd.to_le_bytes());
    packet.push(seq);
    packet.extend((payload.len() as u16).to_le_bytes());
    packet.extend_from_slice(payload);
    packet
}

#[derive(Debug, Default)]
pub struct Decoder {
    pending: Vec<u8>,
    fragments: Fragments,
}

impl Decoder {
    /// Consume arbitrary socket reads, including partial and adjacent packets.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let mut result = Vec::new();
        // Do not duplicate an arbitrarily large caller buffer in pending.
        for chunk in bytes.chunks(MAX_BODY) {
            self.pending.extend_from_slice(chunk);
            let mut cursor = 0;
            while let Some(skip) = self.pending[cursor..].iter().position(|&b| b == SYNC) {
                cursor += skip;
                let candidate = &self.pending[cursor..];
                match inspect(candidate) {
                    Packet::Incomplete => break,
                    Packet::Invalid => {
                        self.fragments.reset();
                        cursor += 1;
                    }
                    Packet::Complete { body, consumed } => {
                        if let Some(frame) = self.fragments.accept(body) {
                            result.push(frame);
                        }
                        cursor += consumed;
                    }
                }
            }
            if self.pending.get(cursor) == Some(&SYNC) {
                self.pending.drain(..cursor);
            } else {
                self.pending.clear();
            }
        }
        result
    }
}

enum Packet<'a> {
    Incomplete,
    Invalid,
    Complete { body: &'a [u8], consumed: usize },
}

// Input starts at a sync byte. Check lengths as soon as the relevant header
// arrives so a corrupt length can't hide a following good frame indefinitely.
fn inspect(input: &[u8]) -> Packet<'_> {
    let Some(&low) = input.get(1) else {
        return Packet::Incomplete;
    };
    let (size, tail) = if low < 128 {
        (usize::from(low), &input[2..])
    } else {
        let Some(&high) = input.get(2) else {
            return Packet::Incomplete;
        };
        if high == 0 || high >= 128 {
            return Packet::Invalid;
        }
        (
            usize::from(high) * 128 + usize::from(low & 127),
            &input[3..],
        )
    };
    if !(4..=MAX_BODY).contains(&size) {
        return Packet::Invalid;
    }
    let Some(&flags) = tail.first() else {
        return Packet::Incomplete;
    };
    if flags & 0xf0 != 0 || tail.get(1).is_some_and(|&reserved| reserved != 0) {
        return Packet::Invalid;
    }
    if flags & 3 == 0 {
        if size < HEADER {
            return Packet::Invalid;
        }
        if tail.len() >= HEADER {
            let declared = usize::from(u16::from_le_bytes([tail[5], tail[6]]));
            let expected = HEADER + declared;
            // A flagged notification may carry a two-byte trailer.
            if size != expected && !(flags & 8 != 0 && size == expected + 2) {
                return Packet::Invalid;
            }
        }
    }
    match tail.get(..size) {
        Some(body) => Packet::Complete {
            body,
            consumed: input.len() - tail.len() + size,
        },
        None => Packet::Incomplete,
    }
}

#[derive(Default, Debug)]
struct Fragments {
    data: Vec<u8>,
    next: u8,
}

impl Fragments {
    fn reset(&mut self) {
        self.data.clear();
        self.next = 0;
    }

    fn accept(&mut self, body: &[u8]) -> Option<Frame> {
        let part = body[0] & 3;
        if part == 0 {
            self.reset();
            return decode_message(&body[2..], body[0] & 8 != 0);
        }
        if part == 1 {
            self.reset();
        }
        let bytes = &body[3..];
        if (part != 1 && self.data.is_empty())
            || body[2] != self.next
            || self.data.len() + bytes.len() > MAX_BODY
        {
            self.reset();
            return None;
        }
        self.data.extend_from_slice(bytes);
        self.next = self.next.wrapping_add(1);
        if part != 3 {
            return None;
        }
        let frame = decode_message(&self.data, false);
        self.reset();
        frame
    }
}

fn decode_message(message: &[u8], allow_trailer: bool) -> Option<Frame> {
    let &[lo, hi, seq, n0, n1, ref data @ ..] = message else {
        return None;
    };
    let size = usize::from(u16::from_le_bytes([n0, n1]));
    if data.len() != size && !(allow_trailer && data.len() == size + 2) {
        return None;
    }
    Some(Frame {
        cmd: u16::from_le_bytes([lo, hi]),
        seq,
        payload: data[..size].to_vec(),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    pub left: Option<Level>,
    pub right: Option<Level>,
    pub case: Option<Level>,
}

/// Decode a successful battery read or a battery notification. An absent
/// component, a zero reading (often a closed case), or a sentinel is unknown.
pub fn battery(frame: &Frame) -> Option<Battery> {
    update_battery(Battery::default(), frame)
}

/// Query replies replace the snapshot. An event can update just one ear,
/// including explicitly marking its last known level as unavailable.
pub fn update_battery(previous: Battery, frame: &Frame) -> Option<Battery> {
    let records = match (frame.cmd, frame.payload.as_slice()) {
        (0x8106, [0, count, pairs @ ..]) | (0x0204, [1, count, pairs @ ..])
            if *count != 0 && usize::from(*count) * 2 == pairs.len() =>
        {
            pairs
        }
        _ => return None,
    };
    let mut result = if frame.cmd == 0x0204 {
        previous
    } else {
        Battery::default()
    };
    let mut seen = 0u8;
    for &[part, raw] in records.as_chunks::<2>().0 {
        let slot = match part {
            1 => &mut result.left,
            2 => &mut result.right,
            3 => &mut result.case,
            _ => continue,
        };
        let bit = 1 << part;
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
        let percent = raw & 0x7f;
        *slot = (1..=100).contains(&percent).then_some(Level {
            percent,
            charging: raw & 0x80 != 0,
        });
    }
    (seen != 0).then_some(result)
}

/// Physical position is reported separately from the battery charging bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EarPosition {
    InCase,
    Out,
    InEar,
}

impl EarPosition {
    fn from_flags(flags: u8) -> Option<Self> {
        // Bit 2 reports the lid and bit 3 reports a fall. Neither changes
        // ear position. Some models set the in-ear bit without the out bit.
        if flags & 0xf0 != 0 {
            return None;
        }
        Some(match flags & 3 {
            0 => Self::InCase,
            1 => Self::Out,
            _ => Self::InEar,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub left: Option<EarPosition>,
    pub right: Option<EarPosition>,
    pub lid_open: Option<bool>,
}

/// Decode a wearing query or event. Some firmware omits the success byte
/// before the count. Exact lengths distinguish this form from error replies.
pub fn placement(frame: &Frame) -> Option<Placement> {
    update_placement(Placement::default(), frame)
}

/// An event can describe a single bud. A direct read is a fresh snapshot.
pub fn update_placement(previous: Placement, frame: &Frame) -> Option<Placement> {
    let records = match (frame.cmd, frame.payload.as_slice()) {
        (0x8109, [0, rest @ ..]) | (0x0204, [2, rest @ ..]) => rest,
        (0x8109, data) => data,
        _ => return None,
    };
    let (&count, pairs) = records.split_first()?;
    if !(1..=3).contains(&count) || usize::from(count) * 2 != pairs.len() {
        return None;
    }
    let mut result = if frame.cmd == 0x0204 {
        previous
    } else {
        Placement::default()
    };
    let mut seen = 0u8;
    for &[part, flags] in pairs.as_chunks::<2>().0 {
        match part {
            1 => result.left = EarPosition::from_flags(flags),
            2 => result.right = EarPosition::from_flags(flags),
            3 => result.lid_open = (flags & 0xf0 == 0).then_some(flags & 4 != 0),
            _ => return None,
        }
        if seen & (1 << part) != 0 {
            return None;
        }
        seen |= 1 << part;
    }
    (result != Placement::default() || result != previous).then_some(result)
}

#[cfg(test)]
mod tests;
