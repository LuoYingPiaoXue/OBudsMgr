//! Free4 gesture bindings. The ear, context and action are separate
//! wire fields. Never infer one side from the other or an absent entry from 0.
//! https://github.com/spizganed/QuickBuds/blob/4c593a31a89005b0e9c334776f374cc2390a06bc/docs/OPPO-PROTOCOL.md#15-gestures
use super::{Frame, request};

/// First index: left/right. Second index: wire action 1 through 6, minus one.
/// None means missing. Some(0) explicitly disables an action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GestureMap {
    pub normal: [[Option<u8>; 6]; 2],
    pub calls: [[Option<u8>; 6]; 2],
    pub cycle: Option<u32>,
}

/// Wire IDs are one-based. A shared ANC cycle is not a per-ear binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureChange {
    Binding {
        side: u8,
        group: u8,
        action: u8,
        function: u8,
    },
    Cycle(u32),
}

impl GestureChange {
    /// Free4 menus confirmed against the owner's HeyMelody screenshots.
    pub fn options(group: u8, action: u8) -> &'static [u8] {
        match (group, action) {
            (1, 1) => &[0, 1],
            (1, 2) => &[0, 1, 5, 6, 3, 0x11],
            (1, 3) => &[0, 5, 6, 3, 0x11],
            (1, 5) => &[0, 7, 0x0a],
            (6, 2) => &[0, 0x1d],
            (6, 6) => &[0, 0x1c],
            _ => &[],
        }
    }

    pub fn apply(self, mut map: GestureMap) -> Option<GestureMap> {
        match self {
            Self::Binding {
                side,
                group,
                action,
                function,
            } => {
                let choices = Self::options(group, action);
                if !choices.contains(&function) || !matches!(side, 1 | 2) {
                    return None;
                }
                let rows = if group == 1 {
                    &mut map.normal
                } else {
                    &mut map.calls
                };
                let slot = &mut rows[usize::from(side - 1)][usize::from(action - 1)];
                if *slot == Some(function) || !choices.contains(&(*slot)?) {
                    return None;
                }
                *slot = Some(function);
            }
            Self::Cycle(mask) => {
                let previous = map.cycle?;
                if mask == 0
                    || mask == previous
                    || (mask | previous) & !0x807 != 0
                    || !map.normal.iter().any(|ear| ear[3] == Some(8))
                {
                    return None;
                }
                map.cycle = Some(mask);
            }
        }
        Some(map)
    }
}

/// Use the exact fresh reply for the full-table write, including unknown rows.
/// Never reconstruct it from visible fields. Reject stale or ambiguous targets.
pub fn gesture_set_request(
    seq: u8,
    change: GestureChange,
    current: GestureMap,
    fresh: Option<&Frame>,
) -> Option<Vec<u8>> {
    change.apply(current)?;
    match change {
        GestureChange::Binding {
            side,
            group,
            action,
            function,
        } => {
            let reply = fresh?;
            let map = gesture_map(reply)?;
            if map.normal != current.normal || map.calls != current.calls {
                return None;
            }
            let mut payload = reply.payload[1..].to_vec();
            let mut matched = false;
            for row in payload[1..].as_chunks_mut::<4>().0 {
                if row[1] == group && row[2] == action && row[0] == 4 {
                    return None;
                }
                if row[..3] == [side, group, action] {
                    if matched {
                        return None;
                    }
                    row[3] = function;
                    matched = true;
                }
            }
            matched.then(|| request(0x0401, seq, &payload))
        }
        GestureChange::Cycle(mask) => {
            let [low, high, _, _] = mask.to_le_bytes();
            let payload = [2, 1, low, high];
            Some(request(
                0x0404,
                seq,
                &payload[..if high == 0 { 3 } else { 4 }],
            ))
        }
    }
}

pub fn gesture_request(seq: u8) -> Vec<u8> {
    request(0x0108, seq, &[])
}

pub fn gesture_map(frame: &Frame) -> Option<GestureMap> {
    let (0x8108, [0, count, rows @ ..]) = (frame.cmd, frame.payload.as_slice()) else {
        return None;
    };
    if rows.len() != 4 * usize::from(*count) {
        return None;
    }
    let mut map = GestureMap::default();
    for &[side, group, action, function] in rows.as_chunks::<4>().0 {
        let table = match group {
            1 => &mut map.normal,
            6 => &mut map.calls,
            _ => continue,
        };
        if !(1..=6).contains(&action) {
            continue;
        }
        let ears = match side {
            1 => 0..1,
            2 => 1..2,
            4 => 0..2,
            _ => continue,
        };
        for ear in ears {
            let slot = &mut table[ear][usize::from(action - 1)];
            if slot.is_some_and(|previous| previous != function) {
                return None;
            }
            *slot = Some(function);
        }
    }
    (map != GestureMap::default()).then_some(map)
}

/// The shared hold cycle uses a different selector from the currently active ANC mode.
pub fn hold_cycle_request(seq: u8) -> Vec<u8> {
    request(0x010c, seq, &[2, 1])
}

pub fn hold_cycle(frame: &Frame) -> Option<u32> {
    let (0x810c, [0, 2, 1, bits @ ..]) = (frame.cmd, frame.payload.as_slice()) else {
        return None;
    };
    if !(1..=4).contains(&bits.len()) {
        return None;
    }
    let mut bytes = [0; 4];
    bytes[..bits.len()].copy_from_slice(bits);
    let mask = u32::from_le_bytes(bytes);
    (mask != 0).then_some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(cmd: u16, payload: &[u8]) -> Frame {
        Frame {
            cmd,
            seq: 2,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn gesture_write_preserves_other_ear_unknown_rows_and_order() {
        let frame = reply(
            0x8108,
            &[0, 4, 2, 1, 1, 0, 4, 9, 45, 77, 1, 1, 1, 0, 1, 6, 2, 29],
        );
        let map = gesture_map(&frame).unwrap();
        let set = GestureChange::Binding {
            side: 1,
            group: 1,
            action: 1,
            function: 1,
        };
        let packet = gesture_set_request(0x42, set, map, Some(&frame)).unwrap();
        let written = &mut crate::Decoder::default().push(&packet)[0];
        assert_eq!((written.cmd, written.seq), (0x0401, 0x42));
        let mut expected = frame.payload[1..].to_vec();
        expected[12] = 1;
        assert_eq!(written.payload, expected);
        assert!(gesture_set_request(2, set, map, None).is_none());
        assert!(
            gesture_set_request(2, set, map, Some(&reply(0x8108, &[0, 1, 1, 1, 1, 0]))).is_none()
        );
        let duplicate = reply(0x8108, &[0, 2, 1, 1, 1, 0, 1, 1, 1, 0]);
        assert!(
            gesture_set_request(2, set, gesture_map(&duplicate).unwrap(), Some(&duplicate))
                .is_none()
        );
        assert!(set.apply(set.apply(map).unwrap()).is_none());
    }

    #[test]
    fn validate_free4_menus_and_shared_cycle() {
        let map = GestureMap {
            normal: [[Some(0), Some(6), Some(5), Some(8), Some(7), Some(0)]; 2],
            cycle: Some(6),
            ..Default::default()
        };
        for (side, group, action, function) in [
            (0, 1, 1, 1),
            (4, 1, 1, 1),
            (1, 1, 1, 5),
            (1, 1, 3, 1),
            (1, 1, 4, 0),
            (1, 6, 2, 29),
            (1, 1, 6, 1),
        ] {
            assert!(
                GestureChange::Binding {
                    side,
                    group,
                    action,
                    function
                }
                .apply(map)
                .is_none()
            );
        }
        for mask in [0, 6, 16, 0x10006] {
            assert!(GestureChange::Cycle(mask).apply(map).is_none());
        }
        for (mask, bytes) in [(7, &[2, 1, 7][..]), (0x806, &[2, 1, 6, 8])] {
            assert_eq!(
                gesture_set_request(8, GestureChange::Cycle(mask), map, None),
                Some(request(0x0404, 8, bytes))
            );
        }
    }

    #[test]
    fn free4_gesture_capture_and_shared_cycle() {
        assert_eq!(gesture_request(2), [0xaa, 7, 0, 0, 8, 1, 2, 0, 0]);
        assert_eq!(hold_cycle_request(3), [0xaa, 9, 0, 0, 12, 1, 3, 2, 0, 2, 1]);
        // 06C010. Identical replies to the two live reads, 18 records each.
        let table = gesture_map(&reply(
            0x8108,
            &[
                0, 18, 1, 1, 1, 0, 1, 1, 2, 6, 1, 1, 3, 5, 1, 1, 4, 8, 1, 1, 6, 0, 1, 1, 5, 7, 2,
                1, 1, 0, 2, 1, 2, 6, 2, 1, 3, 5, 2, 1, 4, 8, 2, 1, 6, 0, 2, 1, 5, 7, 1, 6, 2, 0x1d,
                1, 6, 3, 0, 1, 6, 6, 0x1c, 2, 6, 2, 0x1d, 2, 6, 3, 0, 2, 6, 6, 0x1c,
            ],
        ))
        .unwrap();
        assert_eq!(table.normal, [[0, 6, 5, 8, 7, 0].map(Some); 2]);
        assert_eq!(
            table.calls,
            [[None, Some(29), Some(0), None, None, Some(28)]; 2]
        );
        assert_eq!(hold_cycle(&reply(0x810c, &[0, 2, 1, 6, 0])), Some(6));
        assert_eq!(hold_cycle(&reply(0x810c, &[0, 2, 1, 7, 8])), Some(0x807));
    }

    #[test]
    fn sparse_distinct_and_shared_bindings() {
        let table = gesture_map(&reply(
            0x8108,
            &[0, 4, 2, 1, 2, 6, 1, 1, 2, 5, 4, 6, 2, 29, 2, 1, 5, 0xfe],
        ))
        .unwrap();
        assert_eq!(table.normal[0][1], Some(5));
        assert_eq!(table.normal[1][1], Some(6));
        assert_eq!(table.normal[0][4], None);
        assert_eq!(table.normal[1][4], Some(0xfe));
        assert_eq!(table.calls[0][1], Some(29));
        assert_eq!(table.calls[1][1], Some(29));
    }

    #[test]
    fn rejects_bad_tables_and_current_mode_as_cycle() {
        for bytes in [
            &[0, 0][..],
            &[1, 1, 1, 1, 1, 1],
            &[0, 2, 1, 1, 1, 1],
            &[0, 1, 1, 1, 2],
            &[0, 1, 1, 1, 7, 0],
            &[0, 2, 1, 1, 2, 1, 1, 1, 2, 6],
        ] {
            assert!(gesture_map(&reply(0x8108, bytes)).is_none());
        }
        assert!(gesture_map(&reply(0x8109, &[0, 1, 1, 1, 2, 6])).is_none());
        for bytes in [
            &[0, 1, 1, 6][..],
            &[1, 2, 1, 6],
            &[0, 2, 3, 6],
            &[0, 2, 1],
            &[0, 2, 1, 0],
            &[0, 2, 1, 1, 2, 3, 4, 5],
        ] {
            assert_eq!(hold_cycle(&reply(0x810c, bytes)), None);
        }
    }
}
