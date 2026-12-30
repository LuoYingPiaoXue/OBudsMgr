use super::*;

fn frame(cmd: u16, payload: &[u8]) -> Frame {
    Frame {
        cmd,
        seq: 0xe1,
        payload: payload.to_vec(),
    }
}

fn free4() -> MoreSettings {
    // The Free4 replies to seven of the eight requested IDs, omitting 0x1c.
    let data = [0, 7, 5, 1, 4, 1, 0x0b, 0, 0x11, 1, 0x18, 0, 6, 0, 0x1b, 0];
    let mut state = MoreSettings::default();
    assert!(MoreQuery::Switches.parse(&frame(0x810d, &data), &mut state));
    state
}

#[test]
fn free4_switch_snapshot_and_delta_have_different_semantics() {
    assert_eq!(
        MoreQuery::Switches.request(9),
        request(0x010d, 9, &[8, 5, 4, 11, 17, 24, 6, 27, 28])
    );
    let mut state = free4();
    assert_eq!(
        state,
        MoreSettings {
            dual: Some(true),
            smart_pause: Some(true),
            spatial: Some(false),
            golden: Some(false),
            hi_res: Some(false),
            game: Some(false),
            ..Default::default()
        }
    );
    state.volume = Some(6);
    assert!(more_push(&frame(0x0503, &[1, 4, 0]), &mut state));
    assert_eq!(state.smart_pause, Some(false));
    assert!(more_push(&frame(0x0204, &[5, 1]), &mut state));
    assert_eq!(state.game, Some(true));
    assert_eq!(state.dual, Some(true));
    assert!(MoreQuery::Switches.parse(&frame(0x810d, &[0, 2, 4, 1, 6, 0xff]), &mut state));
    assert_eq!(
        state,
        MoreSettings {
            smart_pause: Some(true),
            volume: Some(6),
            ..Default::default()
        }
    );
}

#[test]
fn invalid_switch_replies_and_unrelated_pushes_leave_state_intact() {
    let mut state = free4();
    for data in [
        &[1, 1, 4, 0][..],
        &[0, 2, 4, 0],
        &[0, 2, 6, 1, 6, 0],
        &[0, 1, 0xff, 1],
    ] {
        assert!(!MoreQuery::Switches.parse(&frame(0x810d, data), &mut state));
    }
    for invalid in [
        frame(0x0503, &[2, 4, 0]),
        frame(0x0204, &[5, 2]),
        frame(0x0204, &[3, 1, 1, 2]),
    ] {
        assert!(!more_push(&invalid, &mut state));
    }
    assert_eq!(state, free4());
}

fn append_device(data: &mut Vec<u8>, id: u8, status: u8, flags: u8, name: &str) {
    let size = u8::try_from(name.len()).unwrap();
    data.extend([id, 0, 0, 0, 0, 2, 3 + size, status, flags, size]);
    data.extend_from_slice(name.as_bytes());
}

#[test]
fn devices_only_show_connected_peers_and_mark_the_local_host_by_flag() {
    let mut data = vec![0, 3];
    append_device(&mut data, 1, 2, 6, " 手机\n\u{202e}一 ");
    append_device(&mut data, 2, 0, 1, "Old PC");
    append_device(&mut data, 3, 2, 3, "本机");
    let mut state = free4();
    assert!(MoreQuery::Devices.parse(&frame(0x8112, &data), &mut state));
    assert_eq!(
        state.devices,
        Some(vec![
            DualDevice {
                name: "本机".into(),
                local: true
            },
            DualDevice {
                name: "手机一".into(),
                local: false
            }
        ])
    );
    assert!(more_push(&frame(0x0204, &[6, 0]), &mut state));
    assert_eq!(state.devices, Some(vec![]));
    assert_eq!(state.dual, Some(true));
}

#[test]
fn malformed_device_list_cannot_partially_replace_the_previous_list() {
    let mut data = vec![0, 2];
    append_device(&mut data, 1, 2, 1, "PC");
    append_device(&mut data, 2, 2, 0, "Phone");
    let expected = MoreSettings {
        devices: Some(vec![]),
        ..free4()
    };
    let mut state = expected.clone();
    for end in 0..data.len() {
        assert!(!MoreQuery::Devices.parse(&frame(0x8112, &data[..end]), &mut state));
        assert_eq!(state, expected);
    }
    for (index, invalid) in [(1, 1), (8, 2), (8, 255), (11, 1)] {
        let mut bad = data.clone();
        bad[index] = invalid;
        assert!(!MoreQuery::Devices.parse(&frame(0x8112, &bad), &mut state));
        assert_eq!(state, expected);
    }
}

#[test]
fn switch_writes_require_known_changes_and_respect_hi_res() {
    for (feature, id, value) in [
        (Feature::Dual, 0x11, false),
        (Feature::SmartPause, 4, false),
        (Feature::Game, 6, true),
        (Feature::Spatial, 0x1b, true),
    ] {
        let change = MoreChange::Switch(feature, value);
        assert!(!change.allowed(&MoreSettings::default()));
        assert!(!MoreChange::Switch(feature, !value).allowed(&free4()));
        assert!(change.allowed(&free4()));
        assert_eq!(change.request(9), request(0x0403, 9, &[id, value.into()]));
        assert_eq!(change.ack(), 0x8403);
        assert_eq!(change.query(), MoreQuery::Switches);
    }
    for hi_res in [None, Some(true)] {
        let state = MoreSettings { hi_res, ..free4() };
        assert!(!MoreChange::Switch(Feature::Spatial, true).allowed(&state));
    }
}

#[test]
fn prompt_volume_accepts_only_levels_one_to_ten() {
    let mut state = free4();
    assert!(!MoreChange::Volume(6).allowed(&state));
    assert!(MoreQuery::Volume.parse(&frame(0x8130, &[0, 6]), &mut state));
    for data in [&[0, 0][..], &[0, 11], &[1, 3], &[0, 8, 2]] {
        assert!(!MoreQuery::Volume.parse(&frame(0x8130, data), &mut state));
    }
    assert_eq!(state.volume, Some(6));
    for level in 0..=u8::MAX {
        let change = MoreChange::Volume(level);
        let valid = (1..=10).contains(&level);
        assert_eq!(change.allowed(&state), valid && level != 6);
        if valid {
            assert_eq!(change.request(7), request(0x0427, 7, &[level]));
        } else {
            assert!(change.request(7).is_empty());
        }
    }
}

#[test]
fn firmware_keeps_both_earbuds_and_the_case_separate() {
    let mut state = free4();
    let reply = frame(0x8105, b"\x00\x041,2,138,2,2,138,3,1,01,3,2,105");
    assert!(MoreQuery::Firmware.parse(&reply, &mut state));
    assert_eq!(state.firmware, [Some(138), Some(138), Some(105)]);
    let partial = frame(0x8105, b"\x00\x032,2,136,1,2,138,3,2,0");
    assert!(MoreQuery::Firmware.parse(&partial, &mut state));
    assert_eq!(state.firmware, [Some(138), Some(136), None]);
    assert_eq!(crate::firmware_version(&partial), Some(136));
}
