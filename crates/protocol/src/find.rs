//! Free4's locator targets both earbuds. The acknowledgement is not an
//! acoustic measurement. The host sends separate start and stop commands.
//! https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/docs/OPPO-PROTOCOL.md#L1012
use super::{EarPosition, Frame, Placement, request};

/// The exact combination of sensor readings confirmed by the user.
/// A covered sensor may report an unoccupied earbud as worn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindTarget {
    Out,
    LeftWorn,
    RightWorn,
    BothWorn,
}

/// In-case or unknown positions cannot be confirmed. The caller must verify
/// connection identity, freshness and confirmation before issuing a start.
pub fn find_target(position: Placement) -> Option<FindTarget> {
    use EarPosition::{InEar, Out};
    Some(match (position.left?, position.right?) {
        (Out, Out) => FindTarget::Out,
        (InEar, Out) => FindTarget::LeftWorn,
        (Out, InEar) => FindTarget::RightWorn,
        (InEar, InEar) => FindTarget::BothWorn,
        _ => return None,
    })
}

pub fn find_request(seq: u8, play: bool) -> Vec<u8> {
    request(0x0400, seq, &[u8::from(play)])
}

pub fn find_ack(frame: &Frame) -> bool {
    frame.cmd == 0x8400 && frame.payload == [0]
}

#[cfg(test)]
mod tests {
    use super::*;
    use EarPosition::{InCase, InEar, Out};

    #[test]
    fn find_distinguishes_each_wear_combination_and_requires_both_buds_out_of_case() {
        let states = [Some(InEar), Some(Out), Some(InCase), None];
        for left in states {
            for right in states {
                let p = Placement {
                    left,
                    right,
                    lid_open: Some(true),
                };
                assert_eq!(
                    find_target(p),
                    match (left, right) {
                        (Some(Out), Some(Out)) => Some(FindTarget::Out),
                        (Some(InEar), Some(Out)) => Some(FindTarget::LeftWorn),
                        (Some(Out), Some(InEar)) => Some(FindTarget::RightWorn),
                        (Some(InEar), Some(InEar)) => Some(FindTarget::BothWorn),
                        _ => None,
                    }
                );
            }
        }
    }

    #[test]
    fn locate_both_and_stop_only_differ_in_payload_and_sequence() {
        assert_eq!(
            find_request(0xf3, true),
            [0xaa, 8, 0, 0, 0, 4, 0xf3, 1, 0, 1]
        );
        assert_eq!(
            find_request(0xf4, false),
            [0xaa, 8, 0, 0, 0, 4, 0xf4, 1, 0, 0]
        );
        let accepted = |cmd, payload| {
            find_ack(&Frame {
                cmd,
                seq: 0xf3,
                payload,
            })
        };
        assert!(accepted(0x8400, vec![0]));
        assert!(!accepted(0x8400, vec![]));
        assert!(!accepted(0x8400, vec![1]));
        assert!(!accepted(0x8400, vec![0, 1]));
        assert!(!accepted(0x8403, vec![0]));
    }
}
