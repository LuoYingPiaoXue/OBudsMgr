//! No radio access. Exercise the production session over the mock RFCOMM link.
use super::*;
use FindStatus::*;

const OUT: &[u8] = &[0, 2, 1, 5, 2, 5];
const LEFT_IN: &[u8] = &[0, 2, 1, 7, 2, 5];
const RIGHT_IN: &[u8] = &[0, 2, 1, 5, 2, 7];
const BOTH_IN: &[u8] = &[0, 2, 1, 7, 2, 7];

impl Rig {
    async fn find_status(&mut self, status: FindStatus) -> State {
        timeout(LIMIT, self.states.wait_for(|s| s.find == status))
            .await
            .unwrap()
            .unwrap()
            .clone()
    }

    async fn find_ready() -> (Self, Peer) {
        Self::find_ready_with(FindTarget::Out, OUT).await
    }

    async fn find_ready_with(target: FindTarget, data: &[u8]) -> (Self, Peer) {
        let (mut rig, mut peer) = Self::more_ready().await;
        rig.commands.send(Command::CheckFind).await.unwrap();
        rig.find_status(Checking).await;
        let seq = peer.expect_frame(0x0109, &[]).await;
        assert!(seq >= 0xf3);
        peer.respond(0x8109, seq, data);
        assert_eq!(
            find_target(rig.find_status(Idle).await.placement),
            Some(target)
        );
        assert!(peer.writes.is_empty());
        (rig, peer)
    }

    async fn arm_find(&mut self, peer: &mut Peer) -> u8 {
        let confirmed = find_target(self.states.borrow().placement).unwrap();
        self.commands
            .send(Command::StartFind(confirmed))
            .await
            .unwrap();
        self.find_status(Starting).await;
        let seq = peer.expect_frame(0x0109, &[]).await;
        assert!(seq >= 0xf3);
        seq
    }

    async fn play_find(&mut self, peer: &mut Peer) {
        self.play_find_with(peer, OUT).await;
    }

    async fn play_find_with(&mut self, peer: &mut Peer, data: &[u8]) {
        let seq = self.arm_find(peer).await;
        peer.respond(0x8109, seq, data);
        let start = peer.expect_frame(0x0400, &[1]).await;
        peer.respond(0x8400, start, &[0]);
        self.find_status(Ringing).await;
    }

    async fn confirm_stop(&mut self, peer: &mut Peer) {
        let stop = peer.expect_frame(0x0400, &[0]).await;
        self.find_status(Stopping).await;
        peer.respond(0x8400, stop, &[0]);
        self.find_status(Stopped).await;
        assert!(peer.writes.is_empty());
    }
}

#[tokio::test]
async fn product_and_current_wear_combination_must_match_before_preflight() {
    let (mut rig, peer) = Rig::connected().await;
    rig.commands
        .send(Command::StartFind(FindTarget::BothWorn))
        .await
        .unwrap();
    rig.find_status(Failed).await;
    assert!(peer.writes.is_empty());
    let (mut rig, mut peer) = Rig::more_ready().await;
    rig.commands
        .send(Command::StartFind(FindTarget::Out))
        .await
        .unwrap();
    rig.find_status(Blocked).await;
    rig.commands.send(Command::CheckFind).await.unwrap();
    let seq = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, seq, RIGHT_IN);
    assert_eq!(
        rig.find_status(Idle).await.placement.right,
        Some(EarPosition::InEar)
    );
    rig.commands
        .send(Command::StartFind(FindTarget::LeftWorn))
        .await
        .unwrap();
    rig.find_status(Blocked).await;
    assert!(peer.writes.is_empty());
    rig.commands.send(Command::CheckFind).await.unwrap();
    let seq = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, seq, OUT);
    assert_eq!(
        find_target(rig.find_status(Idle).await.placement),
        Some(FindTarget::Out)
    );
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn stale_partial_malformed_or_unconfirmed_wear_cannot_start() {
    for data in [
        RIGHT_IN,
        &[0, 2, 1, 5, 2, 4],
        &[0, 1, 1, 5],
        &[0, 2, 1, 5, 1, 5],
        &[2, 1, 5, 2, 5],
        &[0, 2, 1, 5, 2, 0xf5],
    ] {
        let (mut rig, mut peer) = Rig::find_ready().await;
        let seq = rig.arm_find(&mut peer).await;
        peer.respond(0x8109, 0xf2, OUT);
        peer.respond(0x8109, seq.wrapping_sub(1), OUT);
        peer.respond(0x8109, seq, data);
        rig.find_status(Blocked).await;
        assert!(peer.writes.is_empty());
    }
}

#[tokio::test]
async fn worn_confirmation_cannot_authorize_a_different_sensor_combination() {
    for data in [OUT, LEFT_IN, BOTH_IN, &[0, 1, 2, 7], &[0, 2, 1, 4, 2, 7]] {
        let (mut rig, mut peer) = Rig::find_ready_with(FindTarget::RightWorn, RIGHT_IN).await;
        let seq = rig.arm_find(&mut peer).await;
        peer.respond(0x8109, seq, data);
        rig.find_status(Blocked).await;
        assert!(peer.writes.is_empty());
    }
    let (mut rig, mut peer) = Rig::find_ready_with(FindTarget::RightWorn, RIGHT_IN).await;
    let seq = rig.arm_find(&mut peer).await;
    let mut packet = request(0x8109, seq, RIGHT_IN);
    packet.extend(request(0x0204, 0, &[2, 1, 1, 7]));
    peer.packets.send(packet).unwrap();
    rig.find_status(Blocked).await;
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn coalesced_wear_push_overrides_preflight_and_cancel_blocks_late_reply() {
    let (mut rig, mut peer) = Rig::find_ready().await;
    let seq = rig.arm_find(&mut peer).await;
    let mut packet = request(0x8109, seq, OUT);
    packet.extend(request(0x0204, 0, &[2, 1, 2, 7]));
    peer.packets.send(packet).unwrap();
    assert_eq!(
        rig.find_status(Blocked).await.placement.right,
        Some(EarPosition::InEar)
    );
    assert!(peer.writes.is_empty());
    let (mut rig, mut peer) = Rig::find_ready().await;
    let seq = rig.arm_find(&mut peer).await;
    rig.commands.send(Command::StopFind).await.unwrap();
    rig.find_status(Idle).await;
    peer.respond(0x8109, seq, OUT);
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
}

#[tokio::test]
async fn late_safe_preflight_and_lost_start_ack() {
    let (mut rig, mut peer) = Rig::find_ready().await;
    let stale = rig.arm_find(&mut peer).await;
    rig.find_status(Failed).await;
    peer.respond(0x8109, stale, OUT);
    let seq = rig.arm_find(&mut peer).await;
    peer.respond(0x8109, seq, OUT);
    let start = peer.expect_frame(0x0400, &[1]).await;
    peer.respond(0x8400, start.wrapping_add(1), &[0]);
    rig.confirm_stop(&mut peer).await;
}

#[tokio::test]
async fn in_ear_event_and_missing_monitor_reply_force_stop() {
    let (mut rig, mut peer) = Rig::find_ready().await;
    rig.play_find(&mut peer).await;
    peer.respond(0x0204, 0, &[2, 1, 1, 7]);
    rig.confirm_stop(&mut peer).await;
    assert_eq!(rig.states.borrow().placement.left, Some(EarPosition::InEar));
    let (mut rig, mut peer) = Rig::find_ready().await;
    rig.play_find(&mut peer).await;
    let poll = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, poll.wrapping_sub(1), OUT);
    rig.confirm_stop(&mut peer).await;
}

#[tokio::test]
async fn malformed_event_stops_even_before_start_ack_and_normal_stop_is_always_available() {
    let (mut rig, mut peer) = Rig::find_ready().await;
    let seq = rig.arm_find(&mut peer).await;
    peer.respond(0x8109, seq, OUT);
    let start = peer.expect_frame(0x0400, &[1]).await;
    peer.respond(0x0204, 0, &[2, 1, 1]);
    let stop = peer.expect_frame(0x0400, &[0]).await;
    assert_ne!(start % 2, stop % 2);
    peer.respond(0x8400, start, &[0]);
    rig.find_status(Stopping).await;
    peer.respond(0x8400, stop, &[0]);
    rig.find_status(Stopped).await;
    rig.commands.send(Command::CheckFind).await.unwrap();
    let check = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, check, OUT);
    rig.find_status(Idle).await;
    rig.play_find(&mut peer).await;
    rig.commands.send(Command::StopFind).await.unwrap();
    rig.confirm_stop(&mut peer).await;
}

#[tokio::test]
async fn lost_stop_ack_blocks_restart_but_manual_stop_can_retry() {
    let (mut rig, mut peer) = Rig::find_ready().await;
    rig.play_find(&mut peer).await;
    rig.commands.send(Command::StopFind).await.unwrap();
    let stop = peer.expect_frame(0x0400, &[0]).await;
    peer.respond(0x8400, stop, &[1]);
    let retry = peer.expect_frame(0x0400, &[0]).await;
    assert_ne!(retry, stop);
    peer.respond(0x8400, stop, &[0]);
    rig.find_status(Unconfirmed).await;
    for cmd in [
        Command::CheckFind,
        Command::StartFind(FindTarget::Out),
        Command::StopFind,
    ] {
        rig.commands.send(cmd).await.unwrap();
    }
    rig.confirm_stop(&mut peer).await;
}

#[tokio::test]
async fn closing_listener_stops_start_in_flight() {
    for cmd in [Command::Disconnect, Command::Shutdown] {
        let (mut rig, mut peer) = Rig::find_ready().await;
        let seq = rig.arm_find(&mut peer).await;
        peer.respond(0x8109, seq, OUT);
        peer.expect_frame(0x0400, &[1]).await;
        rig.commands.send(cmd).await.unwrap();
        peer.expect_frame(0x0400, &[0]).await;
        assert!(timeout(LIMIT, peer.writes.recv()).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn sustained_readings_keep_ringing_past_five_seconds_until_manual_stop() {
    async fn exercise(target: FindTarget, data: &[u8]) {
        let (mut rig, mut peer) = Rig::find_ready_with(target, data).await;
        let started = Instant::now();
        rig.play_find_with(&mut peer, data).await;
        // Cross the old timeout and wrap the controller sequence counter.
        // Any automatic stop or repeated start would fail expect_frame.
        for _ in 0..14 {
            let seq = peer.expect_frame(0x0109, &[]).await;
            peer.respond(0x8109, seq, data);
        }
        assert!(started.elapsed() > Duration::from_secs(5));
        assert_eq!(rig.states.borrow().find, Ringing);
        rig.commands.send(Command::StopFind).await.unwrap();
        rig.confirm_stop(&mut peer).await;
    }
    tokio::join!(
        exercise(FindTarget::Out, OUT),
        exercise(FindTarget::LeftWorn, LEFT_IN),
        exercise(FindTarget::RightWorn, RIGHT_IN),
        exercise(FindTarget::BothWorn, BOTH_IN),
    );
}

#[tokio::test]
async fn removal_keeps_ringing_but_recovering_the_same_sensor_stops_it() {
    let (mut rig, mut peer) = Rig::find_ready_with(FindTarget::BothWorn, BOTH_IN).await;
    rig.play_find_with(&mut peer, BOTH_IN).await;
    peer.respond(0x0204, 0, &[2, 1, 1, 7]); // same sensor continuously covered
    peer.respond(0x0204, 0, &[2, 1, 1, 5]); // uncover left
    let poll = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, poll, RIGHT_IN);
    let poll = peer.expect_frame(0x0109, &[]).await;
    peer.respond(0x8109, poll, BOTH_IN);
    rig.confirm_stop(&mut peer).await;
}

#[tokio::test]
async fn worn_override_never_covers_docking_missing_status_or_new_wear() {
    for push in [&[2, 1, 2, 4][..], &[2, 1, 2, 0xff], &[2, 1, 1, 7]] {
        let (mut rig, mut peer) = Rig::find_ready_with(FindTarget::RightWorn, RIGHT_IN).await;
        rig.play_find_with(&mut peer, RIGHT_IN).await;
        peer.respond(0x0204, 0, push);
        rig.confirm_stop(&mut peer).await;
    }
}
