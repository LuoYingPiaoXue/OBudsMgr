use super::*;
use MoreChange::{Switch, Volume};

const IDS: &[u8] = &[8, 5, 4, 11, 17, 24, 6, 27, 28];
const SWITCHES: &[u8] = &[0, 7, 5, 1, 4, 1, 11, 0, 17, 1, 24, 0, 6, 0, 27, 0];
const DEVICES: &[u8] = &[
    0, 2, 1, 2, 3, 4, 5, 6, 5, 2, 0, 2, b'A', b'B', 1, 2, 3, 4, 5, 7, 5, 2, 1, 2, b'P', b'C',
];

impl Rig {
    async fn wait_more(&mut self, status: MoreStatus) -> MoreSettings {
        let state = timeout(LIMIT, self.states.wait_for(|s| s.more_status == status))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.battery.left.unwrap().percent, 89);
        state.more.clone()
    }

    pub(super) async fn more_ready() -> (Self, Peer) {
        let (mut rig, mut peer) = Self::connected().await;
        assert_eq!(rig.states.borrow().more_status, MoreStatus::Idle);
        rig.commands
            .send(Command::SetMore(Volume(8)))
            .await
            .unwrap();
        rig.commands.send(Command::ReadMore).await.unwrap();
        rig.commands.send(Command::ReadMore).await.unwrap();
        let seq = peer.expect_frame(0x0103, &[]).await;
        rig.wait_more(MoreStatus::Reading).await;
        peer.report_product(seq, 0x06c010).await;
        peer.switches(SWITCHES).await;
        let seq = peer.expect_frame(0x0112, &[]).await;
        peer.respond(0x8112, seq, DEVICES);
        peer.volume(6).await;
        let seq = peer.expect_frame(0x0105, &[]).await;
        peer.respond(0x8105, seq, b"\x00\x041,2,138,2,2,138,3,1,01,3,2,105");
        let settings = rig.wait_more(MoreStatus::Ready).await;
        assert_eq!(settings.firmware, [Some(138), Some(138), Some(105)]);
        assert_eq!(settings.dual, Some(true));
        assert_eq!(settings.game, Some(false));
        assert_eq!(settings.smart_pause, Some(true));
        assert_eq!(settings.spatial, Some(false));
        assert_eq!(settings.golden, Some(false));
        assert_eq!(settings.volume, Some(6));
        assert_eq!(settings.devices.as_ref().unwrap()[0].name, "PC");
        assert!(settings.devices.unwrap()[0].local);
        (rig, peer)
    }
}

impl Peer {
    async fn switches(&mut self, bytes: &[u8]) {
        let seq = self.expect_frame(0x010d, IDS).await;
        self.respond(0x810d, seq, bytes);
    }
    async fn volume(&mut self, level: u8) {
        let seq = self.expect_frame(0x0130, &[]).await;
        self.respond(0x8130, seq, &[0, level]);
    }
}

#[tokio::test]
async fn unified_push_routing_and_clear_on_disconnect() {
    let (mut rig, peer) = Rig::more_ready().await;
    peer.respond(0x0204, 0, &[5, 1]);
    peer.respond(0x0204, 0xf0, &[6, 0]);
    peer.respond(0x0503, 0xc4, &[1, 4, 0]);
    let actual = timeout(
        LIMIT,
        rig.states.wait_for(|s| s.more.smart_pause == Some(false)),
    )
    .await
    .unwrap()
    .unwrap()
    .more
    .clone();
    assert_eq!(actual.game, Some(true));
    assert_eq!(actual.devices, Some(vec![]));
    assert_eq!(actual.volume, Some(6));
    assert_eq!(actual.dual, Some(true));
    assert!(peer.writes.is_empty());

    rig.commands.send(Command::Disconnect).await.unwrap();
    let idle = rig.wait_for(Phase::Idle).await;
    assert_eq!(idle.more, MoreSettings::default());
    assert_eq!(idle.more_status, MoreStatus::Idle);
}

#[tokio::test]
async fn independent_identification_and_partial_results_on_standard_free4() {
    let (mut rig, mut peer) = Rig::connected().await;
    for cmd in [Command::ReadGestures, Command::ReadMore, Command::ReadEq] {
        rig.commands.send(cmd).await.unwrap();
    }
    let gesture = peer.expect_frame(0x0103, &[]).await;
    let more = peer.expect_frame(0x0103, &[]).await;
    let eq = peer.expect_frame(0x0103, &[]).await;
    assert_ne!(gesture, more);
    assert_ne!(eq, more);
    peer.report_product(more, 0x068c10).await;
    peer.switches(&[0, 1, 17, 1]).await;
    let list = peer.expect_frame(0x0112, &[]).await;
    peer.respond(0x8112, list, &[1]);
    let volume = peer.expect_frame(0x0130, &[]).await;
    peer.respond(0x8130, volume.wrapping_sub(1), &[0, 6]);
    peer.report_firmware().await;
    let actual = rig.wait_more(MoreStatus::Ready).await;
    assert_eq!(actual.dual, Some(true));
    assert_eq!(actual.game, None);
    assert_eq!(actual.volume, None);
    assert_eq!(actual.devices, None);
    assert_eq!(actual.firmware, [Some(138), Some(138), None]);
    rig.commands
        .send(Command::SetMore(Switch(Feature::Game, true)))
        .await
        .unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
}

#[tokio::test]
async fn unsupported_model_rejects_more_writes_and_pushes() {
    let (mut rig, mut peer) = Rig::connected().await;
    rig.commands.send(Command::ReadMore).await.unwrap();
    let id = peer.expect_frame(0x0103, &[]).await;
    peer.report_product(id, 0x030201).await;
    rig.wait_more(MoreStatus::Unsupported).await;
    peer.respond(0x0503, 0, &[1, 17, 1]);
    rig.commands
        .send(Command::SetMore(Switch(Feature::Dual, false)))
        .await
        .unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
    peer.reply();
    peer.expect_placement().await;
    assert_eq!(rig.states.borrow().more, MoreSettings::default());
}

#[tokio::test]
async fn game_settles_without_blocking_battery_and_push_does_not_confirm() {
    let (mut rig, mut peer) = Rig::more_ready().await;
    let change = Switch(Feature::Game, true);
    rig.commands.send(Command::SetMore(change)).await.unwrap();
    peer.switches(SWITCHES).await;
    let ack = peer.expect_frame(0x0403, &[6, 1]).await;
    let start = Instant::now();
    peer.respond(0x8403, ack, &[0]);
    peer.respond(0x0204, 0, &[5, 1]);
    rig.commands
        .send(Command::SetMore(Volume(9)))
        .await
        .unwrap();
    rig.commands.send(Command::ReadMore).await.unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
    peer.reply();
    peer.expect_placement().await;
    let before = rig.wait_more(MoreStatus::Applying(change)).await;
    assert_eq!(before.game, Some(false));
    let mut after = SWITCHES.to_vec();
    after[13] = 1;
    peer.switches(&after).await;
    assert!(start.elapsed() >= Duration::from_millis(1190));
    assert_eq!(rig.wait_more(MoreStatus::Ready).await.game, Some(true));
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn dual_verify_also_queries_devices_and_missing_ack_never_retries() {
    let (mut rig, mut peer) = Rig::more_ready().await;
    rig.commands
        .send(Command::SetMore(Switch(Feature::Dual, false)))
        .await
        .unwrap();
    peer.switches(SWITCHES).await;
    let ack = peer.expect_frame(0x0403, &[17, 0]).await;
    peer.respond(0x8403, ack.wrapping_sub(1), &[0]);
    peer.switches(&[0, 1, 17, 0]).await;
    let devices = peer.expect_frame(0x0112, &[]).await;
    peer.respond(0x8112, devices, &[0, 0]);
    let actual = rig.wait_more(MoreStatus::Ready).await;
    assert_eq!(actual.devices, Some(vec![]));
    assert_eq!(actual.dual, Some(false));
    assert_eq!(actual.game, None);
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn stale_volume_and_conflicting_hires_abort_writes() {
    let (mut rig, mut peer) = Rig::more_ready().await;
    for invalid in [
        Volume(0),
        Volume(11),
        Volume(6),
        Switch(Feature::SmartPause, true),
    ] {
        rig.commands.send(Command::SetMore(invalid)).await.unwrap();
    }
    rig.commands
        .send(Command::SetMore(Volume(9)))
        .await
        .unwrap();
    peer.volume(7).await;
    assert_eq!(rig.wait_more(MoreStatus::Mismatch).await.volume, Some(7));
    rig.commands
        .send(Command::SetMore(Switch(Feature::Spatial, true)))
        .await
        .unwrap();
    peer.switches(&[0, 2, 24, 1, 27, 0]).await;
    let state = timeout(LIMIT, rig.states.wait_for(|s| s.more.hi_res == Some(true)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.more_status, MoreStatus::Mismatch);
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn failed_volume_verification_blocks_edits_until_refresh() {
    let (mut rig, mut peer) = Rig::more_ready().await;
    rig.commands
        .send(Command::SetMore(Volume(7)))
        .await
        .unwrap();
    peer.volume(6).await;
    let ack = peer.expect_frame(0x0427, &[7]).await;
    peer.respond(0x8427, ack, &[0]);
    peer.volume(11).await;
    let actual = rig.wait_more(MoreStatus::Unconfirmed).await;
    assert_eq!(actual.volume, None);
    assert_eq!(actual.game, Some(false));
    rig.commands
        .send(Command::SetMore(Switch(Feature::Game, true)))
        .await
        .unwrap();
    rig.commands.send(Command::ReadMore).await.unwrap();
    peer.switches(&[1]).await;
    let list = peer.expect_frame(0x0112, &[]).await;
    peer.respond(0x8112, list, &[1]);
    peer.volume(7).await;
    let fw = peer.expect_frame(0x0105, &[]).await;
    peer.respond(0x8105, fw, &[1]);
    let actual = rig.wait_more(MoreStatus::Ready).await;
    assert_eq!(
        actual,
        MoreSettings {
            volume: Some(7),
            ..MoreSettings::default()
        }
    );
}
