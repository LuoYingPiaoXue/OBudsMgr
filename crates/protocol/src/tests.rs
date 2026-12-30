use super::*;
use EarPosition::{InCase, InEar, Out};

#[test]
fn free4_eq_reply_keeps_slot_zero_and_rejects_invalid_payloads() {
    assert_eq!(eq_request(2), [0xaa, 7, 0, 0, 0x0f, 1, 2, 0, 0]);
    // Enco Free4 Dynaudio, 06C010. Both real queries returned [00, 00].
    let frames = Decoder::default().push(&[0xaa, 9, 0, 0, 0x0f, 0x81, 2, 2, 0, 0, 0]);
    let mut frame = frames[0].clone();
    assert_eq!(eq_preset(&frame), Some(0));
    frame.payload = vec![0, 8];
    assert_eq!(eq_preset(&frame), Some(8));
    frame.cmd = 0x810c;
    assert_eq!(eq_preset(&frame), None);
    frame.cmd = 0x810f;
    for payload in [vec![], vec![0], vec![1, 0], vec![0, 0, 1]] {
        frame.payload = payload;
        assert_eq!(eq_preset(&frame), None);
    }
}

// Enco Buds2, Windows log, 10:13:38.386 and 10:13:39.483.
// https://github.com/spizganed/QuickBuds/issues/5#issuecomment-6031214261
// https://github.com/user-attachments/files/33138177/quickbuds-log-1791348320.txt
const CAPABILITIES: &[u8] = &[0xaa, 12, 0, 0, 0, 0x81, 1, 5, 0, 0, 0x9b, 0x2c, 0x50, 0x80];
const READ: &[u8] = &[0xaa, 13, 0, 0, 6, 0x81, 0xf0, 6, 0, 0, 2, 1, 100, 2, 100];

#[test]
fn read_request_and_buds2_response() {
    assert_eq!(
        request(0x0106, 0xf0, &[]),
        [0xaa, 7, 0, 0, 6, 1, 0xf0, 0, 0]
    );
    let frames = Decoder::default().push(READ);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].cmd, 0x8106);
    assert_eq!(frames[0].seq, 0xf0);
    let full = Some(Level {
        percent: 100,
        charging: false,
    });
    assert_eq!(
        battery(&frames[0]),
        Some(Battery {
            left: full,
            right: full,
            case: None
        })
    );
}

#[test]
fn every_socket_split_and_back_to_back_messages() {
    let stream = [&[0x55, 0, 1][..], CAPABILITIES, READ, READ].concat();
    for split in 0..=stream.len() {
        let mut decoder = Decoder::default();
        let mut frames = decoder.push(&stream[..split]);
        frames.extend(decoder.push(&stream[split..]));
        assert_eq!(frames.len(), 3, "split at {split}");
        assert_eq!(frames[0].cmd, 0x8100);
        assert_eq!(frames[0].payload, [0, 0x9b, 0x2c, 0x50, 0x80]);
        assert!(battery(&frames[0]).is_none());
        assert_eq!(frames[1], frames[2]);
    }
}

#[test]
fn variable_lengths_and_embedded_sync() {
    for n in [0, 1, 120, 121, 163, 249, 300, MAX_BODY - HEADER] {
        let payload = vec![SYNC; n];
        let bytes = request(0x8122, 42, &payload);
        if n == 121 {
            assert_eq!(bytes[..3], [SYNC, 128, 1]);
        }
        let mut decoder = Decoder::default();
        let frames: Vec<_> = bytes
            .chunks(1)
            .flat_map(|part| decoder.push(part))
            .collect();
        assert_eq!(
            frames,
            [Frame {
                cmd: 0x8122,
                seq: 42,
                payload
            }]
        );
    }
    assert!(request(1, 1, &[0; MAX_BODY]).is_empty());
}

#[test]
fn battery_event_distinguishes_charging_missing_and_unknown() {
    let frame = Frame {
        cmd: 0x0204,
        seq: 0,
        payload: vec![1, 3, 3, 0xff, 2, 0x80 | 95, 1, 0],
    };
    assert_eq!(
        battery(&frame),
        Some(Battery {
            left: None,
            right: Some(Level {
                percent: 95,
                charging: true
            }),
            case: None,
        })
    );
    let event = Frame {
        payload: vec![1, 1, 3, 45],
        ..frame
    };
    assert_eq!(
        battery(&event).unwrap().case,
        Some(Level {
            percent: 45,
            charging: false
        })
    );
}

#[test]
fn unrelated_or_malformed_battery_messages_are_ignored() {
    for (cmd, payload) in [
        (0x8106, vec![]),
        (0x8106, vec![0, 0]),
        (0x8106, vec![1, 1, 1, 90]),
        (0x8106, vec![0, 1, 1]),
        (0x8106, vec![0, 2, 1, 90]),
        (0x8106, vec![0, 1, 1, 90, 2, 3]),
        (0x8106, vec![0, 2, 1, 90, 1, 80]),
        (0x8106, vec![0, 1, 7, 99]),
        (0x8109, vec![0, 1, 1, 3]),
        (0x0204, vec![2, 1, 1, 3]),
    ] {
        assert!(
            battery(&Frame {
                cmd,
                seq: 1,
                payload
            })
            .is_none()
        );
    }
}

#[test]
fn full_buds_in_open_case_have_independent_charging_flags() {
    let docked = Placement {
        left: Some(InCase),
        right: Some(InCase),
        lid_open: Some(true),
    };
    for (cmd, payload) in [
        (0x8109, vec![0, 3, 1, 4, 2, 4, 3, 4]),
        (0x8109, vec![3, 1, 4, 2, 4, 3, 4]),
        (0x0204, vec![2, 3, 1, 4, 2, 4, 3, 4]),
    ] {
        let frame = Frame {
            cmd,
            seq: 0xf2,
            payload,
        };
        assert_eq!(placement(&frame), Some(docked));
        assert_eq!(battery(&frame), None);
    }
    for (raw, charging) in [(0x64, false), (0xe4, true)] {
        let report = Frame {
            cmd: 0x8106,
            seq: 0xf0,
            payload: vec![0, 3, 1, raw, 2, raw, 3, 0x3c],
        };
        let bud = Some(Level {
            percent: 100,
            charging,
        });
        assert_eq!(
            battery(&report),
            Some(Battery {
                left: bud,
                right: bud,
                case: Some(Level {
                    percent: 60,
                    charging: false,
                }),
            })
        );
        assert_eq!(placement(&report), None);
    }
}

#[test]
fn placement_handles_partial_events_and_position_bits() {
    let event = |payload| {
        placement(&Frame {
            cmd: 0x0204,
            seq: 0,
            payload,
        })
    };
    for flags in 0..=15 {
        let state = event(vec![2, 1, 1, flags]).unwrap();
        let expected = match flags {
            0 | 4 | 8 | 12 => InCase,
            1 | 5 | 9 | 13 => Out,
            _ => InEar,
        };
        assert_eq!(state.left, Some(expected));
        assert_eq!(state.right, None);
        assert_eq!(state.lid_open, None);
    }
    assert_eq!(
        event(vec![2, 3, 3, 0, 2, 1, 1, 0x80]),
        Some(Placement {
            left: None,
            right: Some(Out),
            lid_open: Some(false),
        })
    );
}

#[test]
fn both_buds_and_single_bud_wear_transitions() {
    let event = |payload| Frame {
        cmd: 0x0204,
        seq: 0,
        payload,
    };
    let sequence = [(4, InCase), (5, Out), (7, InEar), (4, InCase)];
    let mut state = Placement::default();
    for (flags, expected) in sequence {
        let report = event(vec![2, 3, 1, flags, 2, flags, 3, 4]);
        state = update_placement(state, &report).unwrap();
        assert_eq!(state.left, Some(expected));
        assert_eq!(state.right, Some(expected));
        assert_eq!(state.lid_open, Some(true));
    }
    for part in [1, 2] {
        for (flags, expected) in sequence {
            state = update_placement(state, &event(vec![2, 1, part, flags])).unwrap();
            let (changed, unchanged) = if part == 1 {
                (state.left, state.right)
            } else {
                (state.right, state.left)
            };
            assert_eq!(changed, Some(expected));
            assert_eq!(unchanged, Some(InCase));
            assert_eq!(state.lid_open, Some(true));
        }
    }
    state = update_placement(state, &event(vec![2, 3, 1, 3, 2, 3, 3, 0])).unwrap();
    assert_eq!(state.left, Some(InEar));
    assert_eq!(state.right, Some(InEar));
    assert_eq!(state.lid_open, Some(false));
    state = update_placement(state, &event(vec![2, 1, 2, 1])).unwrap();
    assert_eq!(state.left, Some(InEar));
    assert_eq!(state.right, Some(Out));
    assert_eq!(state.lid_open, Some(false));
}

#[test]
fn placement_drops_unknown_flags_and_stale_session_state() {
    let previous = Placement {
        left: Some(InEar),
        right: Some(InCase),
        lid_open: Some(true),
    };
    let unknown = Frame {
        cmd: 0x0204,
        seq: 0,
        payload: vec![2, 2, 1, 0x17, 3, 0x84],
    };
    let state = update_placement(previous, &unknown).unwrap();
    assert_eq!(state.left, None);
    assert_eq!(state.right, Some(InCase));
    assert_eq!(state.lid_open, None);

    // The first event after a disconnect starts with empty state. A query
    // reply also replaces the whole snapshot even on an existing session.
    let first_event = Frame {
        cmd: 0x0204,
        seq: 0,
        payload: vec![2, 1, 2, 5],
    };
    let query = Frame {
        cmd: 0x8109,
        seq: 0xf2,
        payload: vec![0, 1, 2, 5],
    };
    let fresh = Placement {
        right: Some(Out),
        ..Default::default()
    };
    assert_eq!(placement(&first_event), Some(fresh));
    assert_eq!(update_placement(previous, &query), Some(fresh));
    assert_eq!(
        update_placement(
            fresh,
            &Frame {
                cmd: 0x0204,
                seq: 0,
                payload: vec![2, 1, 2, 0xff],
            }
        ),
        Some(Placement::default())
    );
}

#[test]
fn malformed_or_unrelated_placement_reports_are_ignored() {
    for (cmd, payload) in [
        (0x8109, vec![]),
        (0x8109, vec![0, 0]),
        (0x8109, vec![1, 1, 1, 4]),
        (0x8109, vec![0, 2, 1, 4]),
        (0x8109, vec![1, 1, 4, 2, 4]),
        (0x8109, vec![0, 1, 0, 4]),
        (0x8109, vec![0, 2, 1, 4, 4, 0]),
        (0x8109, vec![0, 2, 1, 0xff, 1, 0]),
        (0x0204, vec![2, 2, 2, 4, 2, 4]),
        (0x0204, vec![2, 1, 3, 0xff]),
        (0x0204, vec![1, 1, 1, 4]),
        (0x8106, vec![0, 1, 1, 4]),
    ] {
        let frame = Frame {
            cmd,
            seq: 0,
            payload,
        };
        assert_eq!(placement(&frame), None, "{frame:?}");
    }
}

#[test]
fn free4_usb_power_and_earbud_removal_are_independent() {
    let reply = |cmd, payload: &[u8]| Frame {
        cmd,
        seq: 0,
        payload: payload.to_vec(),
    };
    let power = |raw| battery(&reply(0x8106, &[0, 3, 1, 0x64, 2, 0x64, 3, raw])).unwrap();
    let offline = power(0x3c);
    let online = power(0xbc);
    assert_eq!(offline.left, online.left);
    assert_eq!(offline.right, online.right);
    assert_eq!(
        offline.case,
        Some(Level {
            percent: 60,
            charging: false
        })
    );
    assert_eq!(
        online.case,
        Some(Level {
            percent: 60,
            charging: true
        })
    );
    for (flags, expected) in [(4, InCase), (5, Out), (7, InEar), (4, InCase)] {
        let event = reply(0x0204, &[2, 3, 1, flags, 2, 4, 3, 4]);
        assert_eq!(
            placement(&event),
            Some(Placement {
                left: Some(expected),
                right: Some(InCase),
                lid_open: Some(true)
            })
        );
        assert!(battery(&event).is_none());
    }
    let unknown = update_battery(online, &reply(0x0204, &[1, 1, 1, 0xff])).unwrap();
    assert!(unknown.left.is_none());
    assert_eq!(unknown.case, online.case);
    let snapshot = update_battery(online, &reply(0x8106, &[0, 1, 1, 100])).unwrap();
    assert!(snapshot.case.is_none());
}

#[test]
fn invalid_sizes_and_headers_resynchronize() {
    for prefix in [
        &[SYNC, 0][..],
        &[SYNC, 128, 128, 0],
        &[SYNC, 129, 0],
        &[SYNC, 129, 32],
        &[SYNC, 4, 0, 0, 0, 0],
        &[SYNC, 12, 0, 1],
        &[SYNC, 127, 0, 0, 6, 0x81, 1, 0, 0],
        &[SYNC, 7, 0, 0, 6, 0x81, 1, 9, 0],
    ] {
        let mut decoder = Decoder::default();
        assert!(decoder.push(prefix).is_empty());
        assert_eq!(decoder.push(READ), Decoder::default().push(READ));
    }
}

#[test]
fn fragment_sequence_and_recovery() {
    let first = [SYNC, 5, 1, 0, 0, 6, 0x81];
    let middle = [SYNC, 7, 2, 0, 1, 0xf0, 6, 0, 0];
    let last = [SYNC, 8, 3, 0, 2, 2, 1, 100, 2, 100];
    let mut decoder = Decoder::default();
    assert!(decoder.push(&middle).is_empty());
    assert!(decoder.push(&first).is_empty());
    assert!(decoder.push(&last).is_empty());
    assert!(decoder.push(&first).is_empty());
    assert!(decoder.push(&middle).is_empty());
    assert_eq!(decoder.push(&last), Decoder::default().push(READ));
    assert!(decoder.push(&last).is_empty());
}

#[test]
fn long_garbage_stream_does_not_accumulate() {
    let mut decoder = Decoder::default();
    assert!(decoder.push(&vec![SYNC; 100_000]).is_empty());
    assert!(decoder.pending.len() <= 2);
    assert_eq!(decoder.push(READ), Decoder::default().push(READ));
    let output = decoder.push(&READ.repeat(1024));
    assert_eq!(output.len(), 1024);
}
