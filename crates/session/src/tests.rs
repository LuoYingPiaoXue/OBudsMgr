use super::*;
use buds_protocol::request;
use buds_transport::Link;
use std::io::{self, Read, Write};
use std::sync::mpsc as sync;
use tokio::time::timeout;

mod auto_connect;
mod find;
mod more;

const LIMIT: Duration = Duration::from_secs(3);
const QUERY: &[u8] = &[0xaa, 7, 0, 0, 6, 1, 0xf0, 0, 0];
const ADDRESS: u64 = 100;

// The peer controls connection completion, RFCOMM reads and EOF. Tests use
// the production task and worker without opening a Bluetooth device.
struct Radio(mpsc::UnboundedSender<Peer>);

struct Peer {
    service: u128,
    open: sync::Sender<()>,
    packets: sync::Sender<Vec<u8>>,
    writes: mpsc::UnboundedReceiver<Vec<u8>>,
}

struct Socket {
    packets: sync::Receiver<Vec<u8>>,
    writes: mpsc::UnboundedSender<Vec<u8>>,
}

impl Transport for Radio {
    fn paired(&self) -> io::Result<Vec<Device>> {
        Ok(vec![
            Device {
                name: "Keyboard".into(),
                connected: true,
                address: 1,
            },
            Device {
                name: "OPPO Enco Buds2".into(),
                connected: false,
                address: ADDRESS,
            },
        ])
    }

    fn connect(&self, address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>> {
        assert_eq!(address, ADDRESS);
        let (writes, output) = mpsc::unbounded_channel();
        let (packets, input) = sync::channel();
        let (open, wait) = sync::channel();
        let peer = Peer {
            service,
            open,
            packets,
            writes: output,
        };
        self.0.send(peer).map_err(|_| io::ErrorKind::Interrupted)?;
        wait.recv_timeout(timeout)
            .map_err(|_| io::ErrorKind::TimedOut)?;
        Ok(Box::new(Socket {
            packets: input,
            writes,
        }))
    }
}

impl Read for Socket {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self.packets.recv_timeout(Duration::from_millis(5)) {
            Ok(packet) => {
                bytes[..packet.len()].copy_from_slice(&packet);
                Ok(packet.len())
            }
            Err(sync::RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
            Err(sync::RecvTimeoutError::Disconnected) => Ok(0),
        }
    }
}

impl Write for Socket {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.writes
            .send(data.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Rig {
    commands: mpsc::Sender<Command>,
    states: watch::Receiver<State>,
    attempts: mpsc::UnboundedReceiver<Peer>,
}

impl Rig {
    async fn new(timing: Timing) -> Self {
        let (radio, attempts) = mpsc::unbounded_channel();
        let (commands, states) = start_with(Radio(radio), timing);
        let mut rig = Self {
            commands,
            states,
            attempts,
        };
        let state = rig.wait_for(Phase::Idle).await;
        assert_eq!(state.devices.len(), 2);
        assert_eq!(state.devices[0].address, ADDRESS);
        assert!(rig.attempts.is_empty());
        rig
    }

    async fn wait_for(&mut self, phase: Phase) -> State {
        timeout(LIMIT, self.states.wait_for(|s| s.phase == phase))
            .await
            .unwrap()
            .unwrap()
            .clone()
    }

    async fn open(&mut self, service: u128) -> Peer {
        if service == PRIMARY {
            self.commands.send(Command::Connect(ADDRESS)).await.unwrap();
        }
        let mut peer = timeout(LIMIT, self.attempts.recv()).await.unwrap().unwrap();
        assert_eq!(peer.service, service);
        peer.open.send(()).unwrap();
        peer.expect_query().await;
        peer
    }
}

impl Peer {
    async fn expect_placement(&mut self) {
        assert_eq!(
            timeout(LIMIT, self.writes.recv()).await.unwrap().unwrap(),
            request(0x0109, 0xf2, &[])
        );
    }

    async fn expect_query(&mut self) {
        assert_eq!(
            timeout(LIMIT, self.writes.recv()).await.unwrap().unwrap(),
            QUERY
        );
    }

    fn reply(&self) {
        let raw = request(0x8106, 0xf0, &[0, 2, 1, 89, 2, 83]);
        self.packets.send(raw[..3].to_vec()).unwrap();
        self.packets.send(raw[3..].to_vec()).unwrap();
    }
}

#[tokio::test]
async fn query_push_refresh_and_eof() {
    let mut rig = Rig::new(TIMING).await;
    let mut peer = rig.open(PRIMARY).await;
    peer.reply();
    let state = rig.wait_for(Phase::Connected).await;
    assert_eq!(state.battery.left.unwrap().percent, 89);
    assert!(state.battery.case.is_none() && state.updated.is_some());
    peer.expect_placement().await;
    rig.commands.send(Command::Scan).await.unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
    assert!(rig.states.borrow().refreshing);
    peer.reply();
    timeout(LIMIT, rig.states.wait_for(|s| !s.refreshing))
        .await
        .unwrap()
        .unwrap();
    peer.packets
        .send(request(0x0204, 0, &[1, 1, 3, 0x80 | 53]))
        .unwrap();
    let latest = timeout(LIMIT, rig.states.wait_for(|s| s.battery.case.is_some()))
        .await
        .unwrap()
        .unwrap()
        .clone();
    assert_eq!(
        latest.battery.case,
        Some(Level {
            percent: 53,
            charging: true
        })
    );
    assert_eq!(latest.battery.left.unwrap().percent, 89);
    assert_eq!(latest.battery.right.unwrap().percent, 83);
    drop(peer);
    let state = rig.wait_for(Phase::Error).await;
    assert_eq!(state.battery, Battery::default());
    assert!(state.updated.is_none() && state.active.is_none());
    assert!(rig.attempts.is_empty());
}

#[tokio::test]
async fn silent_primary_switches_service_and_manual_disconnect_clears_values() {
    let mut rig = Rig::new(Timing {
        response: Duration::from_millis(250),
        ..TIMING
    })
    .await;
    let first = rig.open(PRIMARY).await;
    first
        .packets
        .send(request(0x8109, 0xf0, &[0, 1, 1, 3]))
        .unwrap();
    let second = rig.open(ALTERNATE).await;
    assert_eq!(rig.states.borrow().phase, Phase::Connecting);
    assert!(rig.states.borrow().updated.is_none());
    second.reply();
    rig.wait_for(Phase::Connected).await;
    rig.commands.send(Command::Disconnect).await.unwrap();
    let state = rig.wait_for(Phase::Idle).await;
    assert!(state.updated.is_none() && state.active.is_none());
    assert_eq!(state.battery, Battery::default());
}

#[tokio::test]
async fn two_silent_services_do_not_report_a_success() {
    let mut rig = Rig::new(Timing {
        response: Duration::from_millis(150),
        ..TIMING
    })
    .await;
    let _one = rig.open(PRIMARY).await;
    let _two = rig.open(ALTERNATE).await;
    let state = rig.wait_for(Phase::Error).await;
    assert!(state.updated.is_none() && !state.refreshing);
    assert_eq!(state.battery, Battery::default());
    assert!(state.detail.contains("超时"));
}

#[tokio::test]
async fn periodic_refresh_without_a_reply_expires() {
    let mut rig = Rig::new(Timing {
        poll: Duration::from_millis(80),
        response: Duration::from_millis(250),
        ..TIMING
    })
    .await;
    let mut peer = rig.open(PRIMARY).await;
    peer.reply();
    rig.wait_for(Phase::Connected).await;
    peer.expect_placement().await;
    peer.expect_query().await;
    let state = rig.wait_for(Phase::Error).await;
    assert!(state.updated.is_none());
    assert!(rig.attempts.is_empty());
}

#[tokio::test]
async fn free4_single_ear_removal_is_not_a_docking_event() {
    use EarPosition::{InEar, Out};
    let mut rig = Rig::new(TIMING).await;
    let mut peer = rig.open(PRIMARY).await;
    peer.packets
        .send(request(0x8106, 0xf0, &[0, 2, 1, 100, 2, 100]))
        .unwrap();
    peer.expect_placement().await;
    // Direct reply and two wear notifications captured with the case open.
    for (cmd, prefix, flags, right) in [
        (0x8109, 0, 7, InEar),
        (0x0204, 2, 5, Out),
        (0x0204, 2, 7, InEar),
    ] {
        peer.packets
            .send(request(cmd, 0xf2, &[prefix, 3, 1, 7, 2, flags, 3, 4]))
            .unwrap();
        let expected = Placement {
            left: Some(InEar),
            right: Some(right),
            lid_open: Some(true),
        };
        let state = timeout(LIMIT, rig.states.wait_for(|s| s.placement == expected))
            .await
            .unwrap()
            .unwrap()
            .clone();
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.battery.right.unwrap().percent, 100);
        assert!(state.battery.case.is_none());
    }
    assert!(
        timeout(Duration::from_millis(1250), peer.writes.recv())
            .await
            .is_err()
    );
    rig.commands.send(Command::Disconnect).await.unwrap();
    assert_eq!(
        rig.wait_for(Phase::Idle).await.placement,
        Placement::default()
    );
}

#[tokio::test]
async fn free4_keeps_position_and_charging_independent() {
    let mut rig = Rig::new(TIMING).await;
    let mut peer = rig.open(PRIMARY).await;
    peer.packets
        .send(request(0x8106, 0xf0, &[0, 3, 1, 100, 2, 100, 3, 60]))
        .unwrap();
    peer.expect_placement().await;
    peer.packets
        .send(request(0x8109, 0xf2, &[0, 3, 1, 4, 2, 4, 3, 4]))
        .unwrap();
    let s = timeout(
        LIMIT,
        rig.states.wait_for(|s| s.placement.lid_open == Some(true)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(s.phase, Phase::Connected);
    assert_eq!(s.placement.left, Some(EarPosition::InCase));
    assert_eq!(s.placement.right, Some(EarPosition::InCase));
    assert_eq!(
        s.battery.left.unwrap(),
        Level {
            percent: 100,
            charging: false
        }
    );
    peer.packets
        .send(request(0x0204, 0, &[2, 1, 1, 5]))
        .unwrap();
    peer.packets
        .send(request(0x0204, 1, &[1, 1, 2, 0x80 | 90]))
        .unwrap();
    let s = timeout(
        LIMIT,
        rig.states
            .wait_for(|s| s.battery.right.is_some_and(|l| l.charging)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(s.placement.left, Some(EarPosition::Out));
    assert_eq!(s.placement.right, Some(EarPosition::InCase));
    assert_eq!(s.battery.left.unwrap().percent, 100);
    assert_eq!(s.battery.case.unwrap().percent, 60);
    // A later position change should schedule a battery check, even if
    // no battery push arrives. The other bud's charging bit stays intact.
    peer.packets
        .send(request(0x0204, 2, &[2, 3, 1, 4, 2, 4, 3, 4]))
        .unwrap();
    peer.expect_query().await;
    peer.packets
        .send(request(0x8106, 0xf0, &[0, 3, 1, 100, 2, 0xda, 3, 0xbc]))
        .unwrap();
    peer.expect_placement().await;
    let s = timeout(
        LIMIT,
        rig.states
            .wait_for(|s| s.battery.case.is_some_and(|l| l.charging)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(s.placement.left, Some(EarPosition::InCase));
    assert_eq!(s.battery.case.unwrap().percent, 60);
    assert!(s.battery.right.unwrap().charging);
    rig.commands.send(Command::Disconnect).await.unwrap();
    assert_eq!(
        rig.wait_for(Phase::Idle).await.placement,
        Placement::default()
    );
}

#[tokio::test]
async fn cancel_pending_connect_and_stop_while_reading() {
    let mut rig = Rig::new(TIMING).await;
    rig.commands.send(Command::Connect(ADDRESS)).await.unwrap();
    let mut stale = timeout(LIMIT, rig.attempts.recv()).await.unwrap().unwrap();
    rig.commands.send(Command::Disconnect).await.unwrap();
    rig.wait_for(Phase::Idle).await;
    let _live = rig.open(PRIMARY).await;
    stale.open.send(()).unwrap();
    assert!(timeout(LIMIT, stale.writes.recv()).await.unwrap().is_none());
    rig.commands.send(Command::Shutdown).await.unwrap();
    timeout(LIMIT, rig.commands.closed()).await.unwrap();
    let state = rig.states.borrow();
    assert!(state.updated.is_none() && state.active.is_none());
    assert_eq!(state.phase, Phase::Idle);
}

#[tokio::test]
async fn reject_unknown_addresses_and_allow_rescan() {
    let mut rig = Rig::new(TIMING).await;
    rig.commands.send(Command::Connect(42)).await.unwrap();
    rig.wait_for(Phase::Error).await;
    assert!(rig.attempts.is_empty());
    rig.commands.send(Command::Scan).await.unwrap();
    rig.wait_for(Phase::Idle).await;
}

impl Peer {
    // Match the entire request except its session-assigned sequence number.
    async fn expect_frame(&mut self, cmd: u16, payload: &[u8]) -> u8 {
        let packet = timeout(LIMIT, self.writes.recv()).await.unwrap().unwrap();
        let seq = packet[6];
        assert_eq!(packet, request(cmd, seq, payload));
        seq
    }

    fn respond(&self, cmd: u16, seq: u8, payload: &[u8]) {
        self.packets.send(request(cmd, seq, payload)).unwrap();
    }

    // First product response on a link. The optional color read must never
    // hold up the feature reads, even when the peer leaves it unanswered.
    async fn report_product(&mut self, seq: u8, product: u32) -> u8 {
        let [a, b, c, _] = product.to_le_bytes();
        self.respond(0x8103, seq, &[0, a, b, c]);
        let color = self.expect_frame(0x010b, &[]).await;
        assert_eq!(color, 0xf1);
        color
    }

    async fn report_firmware(&mut self) {
        let fw = self.expect_frame(0x0105, &[]).await;
        self.respond(0x8105, fw, b"\x00\x031,2,138,2,2,138,3,1,105");
    }
}

impl Rig {
    async fn wait_anc(&mut self, expected: AncStatus) {
        let state = timeout(LIMIT, self.states.wait_for(|s| s.anc == expected))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.battery.left.unwrap().percent, 89);
    }

    async fn wait_eq(&mut self, expected: EqStatus) {
        let state = timeout(LIMIT, self.states.wait_for(|s| s.eq == expected))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.battery.left.unwrap().percent, 89);
    }

    async fn wait_gestures(&mut self, expected: GestureStatus) {
        let state = timeout(LIMIT, self.states.wait_for(|s| s.gestures == expected))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.phase, Phase::Connected);
        assert_eq!(state.battery.left.unwrap().percent, 89);
    }

    async fn eq_ready(product: u32) -> (Self, Peer) {
        let (mut rig, mut peer) = Self::connected().await;
        rig.commands.send(Command::ReadEq).await.unwrap();
        let id = peer.expect_frame(0x0103, &[]).await;
        peer.report_product(id, product).await;
        peer.report_firmware().await;
        let read = peer.expect_frame(0x010f, &[]).await;
        peer.respond(0x810f, read, &[0, 0]);
        rig.wait_eq(EqStatus::Ready(0)).await;
        assert_eq!(
            rig.states.borrow().eq_profile,
            EqProfile::for_product(product)
                .unwrap()
                .with_firmware(Some(138))
        );
        (rig, peer)
    }

    async fn connected() -> (Self, Peer) {
        let mut rig = Self::new(TIMING).await;
        let mut peer = rig.open(PRIMARY).await;
        peer.reply();
        rig.wait_for(Phase::Connected).await;
        peer.expect_placement().await;
        peer.respond(0x8109, 0xf2, &[0, 2, 1, 3, 2, 3]);
        (rig, peer)
    }

    async fn identify(product: u32) -> (Self, Peer) {
        let (mut rig, mut peer) = Self::connected().await;
        // Neither pairing nor a battery response authorizes an ANC write.
        rig.commands
            .send(Command::SetAnc(AncMode::Deep))
            .await
            .unwrap();
        rig.commands.send(Command::ReadAnc).await.unwrap();
        let seq = peer.expect_frame(0x0103, &[]).await;
        rig.wait_anc(AncStatus::Reading).await;
        peer.report_product(seq, product).await;
        (rig, peer)
    }

    async fn free4_ready() -> (Self, Peer) {
        let (mut rig, mut peer) = Self::identify(0x06c010).await;
        let seq = peer.expect_frame(0x010c, &[1, 1]).await;
        peer.respond(0x810c, seq, &[0, 1, 1, 0x10, 0]);
        rig.wait_anc(AncStatus::Ready(AncMode::Deep)).await;
        (rig, peer)
    }

    async fn apply_medium(&mut self, peer: &mut Peer) -> u8 {
        self.commands
            .send(Command::SetAnc(AncMode::Medium))
            .await
            .unwrap();
        let seq = peer.expect_frame(0x0404, &[1, 1, 0x20]).await;
        peer.respond(0x8404, seq, &[0]);
        let verify = peer.expect_frame(0x010c, &[1, 1]).await;
        // A successful ACK alone cannot certify the current mode.
        assert_eq!(
            self.states.borrow().anc,
            AncStatus::Applying(AncMode::Medium)
        );
        verify
    }

    async fn assert_write_blocked(&self, peer: &mut Peer, mode: AncMode) {
        self.commands.send(Command::SetAnc(mode)).await.unwrap();
        // The next wire request must be the battery refresh, not a write.
        self.commands.send(Command::Refresh).await.unwrap();
        peer.expect_query().await;
    }
}

#[tokio::test]
async fn free4_write_requires_readback_and_accepts_mode_push() {
    let (mut rig, mut peer) = Rig::free4_ready().await;
    let seq = rig.apply_medium(&mut peer).await;
    peer.respond(0x810c, seq, &[0, 1, 1, 0x20, 0]);
    rig.wait_anc(AncStatus::Ready(AncMode::Medium)).await;
    peer.respond(0x0204, 0, &[3, 1, 1, 0, 8]);
    rig.wait_anc(AncStatus::Ready(AncMode::Adaptive)).await;
    rig.assert_write_blocked(&mut peer, AncMode::Adaptive).await;
}

#[tokio::test]
async fn free4_readback_mismatch_reports_actual_mode() {
    let (mut rig, mut peer) = Rig::free4_ready().await;
    let seq = rig.apply_medium(&mut peer).await;
    peer.respond(0x810c, seq, &[0, 1, 1, 0, 1]);
    rig.wait_anc(AncStatus::Mismatch(AncMode::Transparency))
        .await;
}

#[tokio::test]
async fn free4_wrong_sequence_cannot_confirm_write() {
    let (mut rig, mut peer) = Rig::free4_ready().await;
    let seq = rig.apply_medium(&mut peer).await;
    peer.respond(0x810c, seq.wrapping_add(1), &[0, 1, 1, 0x20, 0]);
    rig.wait_anc(AncStatus::Unconfirmed).await;
    rig.assert_write_blocked(&mut peer, AncMode::Light).await;
}

#[tokio::test]
async fn anc_timeout_preserves_battery_but_blocks_writes() {
    let (mut rig, mut peer) = Rig::identify(0x06c010).await;
    peer.expect_frame(0x010c, &[1, 1]).await;
    rig.wait_anc(AncStatus::Failed).await;
    rig.assert_write_blocked(&mut peer, AncMode::Medium).await;
}

#[tokio::test]
async fn unknown_product_cannot_write_anc() {
    let (mut rig, mut peer) = Rig::identify(0x332211).await;
    rig.wait_anc(AncStatus::Unsupported).await;
    assert_eq!(rig.states.borrow().product_id, Some(0x332211));
    assert_eq!(rig.states.borrow().color_id, None);
    rig.assert_write_blocked(&mut peer, AncMode::Medium).await;
}

#[tokio::test]
async fn artwork_identity_matches_requests_and_resets_with_the_link() {
    let mut rig = Rig::new(TIMING).await;
    for color in [3, 0] {
        let mut peer = rig.open(PRIMARY).await;
        peer.reply();
        rig.wait_for(Phase::Connected).await;
        peer.expect_placement().await;
        rig.commands.send(Command::ReadEq).await.unwrap();
        let seq = peer.expect_frame(0x0103, &[]).await;
        peer.respond(0x810b, 0xf1, &[0, 7]);
        peer.respond(0x8103, seq + 1, &[0, 1, 2, 3]);
        let query = peer.report_product(seq, 0x06c010).await;
        peer.respond(0x810b, query + 1, &[0, 8]);
        peer.report_firmware().await;
        let eq = peer.expect_frame(0x010f, &[]).await;
        peer.respond(0x810f, eq, &[0, 1]);
        rig.wait_eq(EqStatus::Ready(1)).await;
        assert_eq!(rig.states.borrow().product_id, Some(0x06c010));
        assert_eq!(rig.states.borrow().color_id, None);
        peer.respond(0x810b, query, &[0, color]);
        peer.respond(0x810b, query, &[0, 4]);
        rig.commands.send(Command::Refresh).await.unwrap();
        peer.expect_query().await;
        peer.reply();
        peer.expect_placement().await;
        timeout(LIMIT, rig.states.wait_for(|s| !s.refreshing))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rig.states.borrow().color_id, Some(color));
        rig.commands.send(Command::Disconnect).await.unwrap();
        let idle = rig.wait_for(Phase::Idle).await;
        assert_eq!((idle.product_id, idle.color_id), (None, None));
    }
}

#[tokio::test]
async fn older_product_retains_identity_independently_of_audio_support() {
    for (reply, expected) in [
        (None, None),
        (Some(&[1, 3][..]), None),
        (Some(&[0][..]), None),
        (Some(&[0, 2][..]), Some(2)),
    ] {
        let (mut rig, mut peer) = Rig::connected().await;
        rig.commands.send(Command::ReadEq).await.unwrap();
        let seq = peer.expect_frame(0x0103, &[]).await;
        let color = peer.report_product(seq, 0x060c12).await;
        if let Some(payload) = reply {
            peer.respond(0x810b, color, payload);
        }
        rig.wait_eq(EqStatus::Unsupported).await;
        rig.commands.send(Command::ReadAnc).await.unwrap();
        let seq = peer.expect_frame(0x0103, &[]).await;
        peer.respond(0x8103, seq, &[0, 0x12, 0x0c, 6]);
        rig.wait_anc(AncStatus::Unsupported).await;
        assert_eq!(rig.states.borrow().product_id, Some(0x060c12));
        assert_eq!(rig.states.borrow().color_id, expected);
        assert_eq!(rig.states.borrow().eq_profile, EqProfile::default());
        assert!(peer.writes.is_empty());
    }
}

#[tokio::test]
async fn lost_ack_triggers_only_a_read_and_never_replays_the_write() {
    let (mut rig, mut peer) = Rig::free4_ready().await;
    let set = Command::SetAnc(AncMode::Adaptive);
    rig.commands.send(set).await.unwrap();
    peer.expect_frame(0x0404, &[1, 1, 0, 8]).await;
    rig.commands.send(set).await.unwrap();
    let seq = peer.expect_frame(0x010c, &[1, 1]).await;
    peer.respond(0x810c, seq, &[0, 1, 1, 0, 8]);
    rig.wait_anc(AncStatus::Ready(AncMode::Adaptive)).await;
}

#[tokio::test]
async fn eq_queries_only_on_demand_and_rechecks_product_after_disconnect() {
    let (mut rig, mut peer) = Rig::connected().await;
    assert_eq!(rig.states.borrow().eq, EqStatus::Idle);
    rig.commands.send(Command::SetEq(3)).await.unwrap();
    rig.commands.send(Command::ReadEq).await.unwrap();
    rig.commands.send(Command::ReadEq).await.unwrap();
    let id = peer.expect_frame(0x0103, &[]).await;
    rig.wait_eq(EqStatus::Reading).await;
    peer.report_product(id, 0x06c010).await;
    peer.report_firmware().await;
    let seq = peer.expect_frame(0x010f, &[]).await;
    // Even an identified device cannot accept a write before its first read.
    rig.commands.send(Command::SetEq(3)).await.unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
    peer.reply();
    peer.expect_placement().await;
    peer.respond(0x810f, seq, &[0, 0]);
    rig.wait_eq(EqStatus::Ready(0)).await;

    rig.commands.send(Command::ReadEq).await.unwrap();
    let next = peer.expect_frame(0x010f, &[]).await;
    assert_ne!(seq, next);
    peer.respond(0x810f, seq, &[0, 6]);
    peer.respond(0x810f, next, &[0, 2]);
    rig.wait_eq(EqStatus::Ready(2)).await;
    assert!(peer.writes.is_empty());
    rig.commands.send(Command::Disconnect).await.unwrap();
    assert_eq!(rig.wait_for(Phase::Idle).await.eq, EqStatus::Idle);
    assert_eq!(rig.states.borrow().eq_profile, EqProfile::default());

    let mut second = rig.open(PRIMARY).await;
    second.reply();
    rig.wait_for(Phase::Connected).await;
    second.expect_placement().await;
    rig.commands.send(Command::ReadEq).await.unwrap();
    let id = second.expect_frame(0x0103, &[]).await;
    second.report_product(id, 0x030201).await;
    rig.wait_eq(EqStatus::Unsupported).await;
    rig.commands.send(Command::SetEq(1)).await.unwrap();
    rig.commands.send(Command::Refresh).await.unwrap();
    second.expect_query().await;
}

#[tokio::test]
async fn eq_and_anc_can_identify_and_read_concurrently() {
    let (mut rig, mut peer) = Rig::connected().await;
    rig.commands.send(Command::ReadAnc).await.unwrap();
    rig.commands.send(Command::ReadEq).await.unwrap();
    let anc_id = peer.expect_frame(0x0103, &[]).await;
    let eq_id = peer.expect_frame(0x0103, &[]).await;
    assert_ne!(anc_id, eq_id);
    peer.report_product(eq_id, 0x06c010).await;
    peer.report_firmware().await;
    let eq = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x8103, anc_id, &[0, 0x10, 0xc0, 6]);
    let anc = peer.expect_frame(0x010c, &[1, 1]).await;
    peer.respond(0x810c, anc, &[0, 1, 1, 0x10, 0]);
    rig.wait_anc(AncStatus::Ready(AncMode::Deep)).await;
    let verify = rig.apply_medium(&mut peer).await;
    peer.respond(0x810f, eq, &[0, 0]);
    rig.wait_eq(EqStatus::Ready(0)).await;
    assert_eq!(
        rig.states.borrow().anc,
        AncStatus::Applying(AncMode::Medium)
    );
    peer.respond(0x810c, verify, &[0, 1, 1, 0x20, 0]);
    rig.wait_anc(AncStatus::Ready(AncMode::Medium)).await;
    assert_eq!(rig.states.borrow().eq, EqStatus::Ready(0));
}

#[tokio::test]
async fn eq_timeout_and_bad_replies_preserve_the_session_and_anc() {
    let (mut rig, mut peer) = Rig::free4_ready().await;
    rig.commands.send(Command::ReadEq).await.unwrap();
    let id = peer.expect_frame(0x0103, &[]).await;
    peer.respond(0x8103, id, &[0, 0x10, 0xc0, 6]);
    peer.report_firmware().await;
    let seq = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x810f, seq + 1, &[0, 2]);
    peer.respond(0x810c, seq, &[0, 1, 1, 0x40, 0]);
    rig.wait_eq(EqStatus::Failed).await;
    peer.respond(0x810f, seq, &[0, 0]);
    rig.commands.send(Command::ReadEq).await.unwrap();
    let retry = peer.expect_frame(0x010f, &[]).await;
    rig.wait_eq(EqStatus::Reading).await;
    peer.respond(0x810f, retry, &[1, 0]);
    rig.wait_eq(EqStatus::Failed).await;
    assert_eq!(rig.states.borrow().anc, AncStatus::Ready(AncMode::Deep));
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn dynaudio_eq_write_requires_matching_readback_and_blocks_while_busy() {
    let (mut rig, mut peer) = Rig::eq_ready(0x06c010).await;
    rig.commands.send(Command::SetEq(0)).await.unwrap();
    rig.commands.send(Command::SetEq(3)).await.unwrap();
    let set = peer.expect_frame(0x0406, &[3]).await;
    rig.wait_eq(EqStatus::Applying(3)).await;
    rig.commands.send(Command::SetEq(8)).await.unwrap();
    rig.commands.send(Command::ReadEq).await.unwrap();
    peer.respond(0x8406, set, &[0]);
    let verify = peer.expect_frame(0x010f, &[]).await;
    assert_eq!(rig.states.borrow().eq, EqStatus::Applying(3));
    peer.respond(0x810f, set, &[0, 8]);
    peer.respond(0x810f, verify, &[0, 3]);
    rig.wait_eq(EqStatus::Ready(3)).await;
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn standard_free4_rejects_dynaudio_slots_and_reports_actual_eq_on_mismatch() {
    let (mut rig, mut peer) = Rig::eq_ready(0x068c10).await;
    for slot in [3, 8, 1] {
        rig.commands.send(Command::SetEq(slot)).await.unwrap();
    }
    let set = peer.expect_frame(0x0406, &[1]).await;
    peer.respond(0x8406, set, &[0]);
    let verify = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x810f, verify, &[0, 2]);
    rig.wait_eq(EqStatus::Mismatch(2)).await;
    assert_eq!(rig.states.borrow().eq.confirmed(), Some(2));
    rig.commands.send(Command::SetEq(2)).await.unwrap();
    rig.commands.send(Command::SetEq(0)).await.unwrap();
    let set = peer.expect_frame(0x0406, &[0]).await;
    peer.respond(0x8406, set, &[0]);
    let verify = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x810f, verify, &[0, 0]);
    rig.wait_eq(EqStatus::Ready(0)).await;
}

#[tokio::test]
async fn lost_eq_ack_queries_once_and_missing_readback_blocks_further_writes() {
    let (mut rig, mut peer) = Rig::eq_ready(0x06c010).await;
    rig.commands.send(Command::SetEq(8)).await.unwrap();
    let set = peer.expect_frame(0x0406, &[8]).await;
    peer.respond(0x8406, set.wrapping_sub(1), &[0]);
    let read = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x8406, set, &[0]);
    peer.respond(0x810f, read.wrapping_add(1), &[0, 8]);
    rig.wait_eq(EqStatus::Unconfirmed).await;
    assert_eq!(rig.states.borrow().eq.confirmed(), None);
    peer.respond(0x810f, read, &[0, 8]);
    rig.commands.send(Command::SetEq(3)).await.unwrap();
    rig.commands.send(Command::ReadEq).await.unwrap();
    let retry = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x810f, retry, &[0, 8]);
    rig.wait_eq(EqStatus::Ready(8)).await;
}

#[tokio::test]
async fn missing_or_failed_firmware_reply_still_reads_eq_without_versioned_slots() {
    for silent in [true, false] {
        let (mut rig, mut peer) = Rig::connected().await;
        rig.commands.send(Command::ReadEq).await.unwrap();
        let id = peer.expect_frame(0x0103, &[]).await;
        peer.report_product(id, 0x06c010).await;
        let fw = peer.expect_frame(0x0105, &[]).await;
        if !silent {
            peer.respond(0x8105, fw, &[1]);
        }
        let read = peer.expect_frame(0x010f, &[]).await;
        peer.respond(0x8105, fw, b"\x00\x021,2,138,2,2,138");
        peer.respond(0x810f, read, &[0, 0]);
        rig.wait_eq(EqStatus::Ready(0)).await;
        assert_eq!(
            rig.states.borrow().eq_profile,
            EqProfile::for_product(0x06c010).unwrap()
        );
        for slot in [7, 8, 3] {
            rig.commands.send(Command::SetEq(slot)).await.unwrap();
        }
        peer.expect_frame(0x0406, &[3]).await;
    }
}

#[tokio::test]
async fn gestures_read_on_demand_refresh_without_a_cycle_and_reset_on_disconnect() {
    let (mut rig, mut peer) = Rig::connected().await;
    assert_eq!(rig.states.borrow().gestures, GestureStatus::Idle);
    rig.commands.send(Command::ReadGestures).await.unwrap();
    rig.commands.send(Command::ReadGestures).await.unwrap();
    let id = peer.expect_frame(0x0103, &[]).await;
    rig.wait_gestures(GestureStatus::Reading).await;
    peer.report_product(id, 0x06c010).await;
    let read = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read, &[0, 3, 1, 1, 2, 6, 2, 1, 4, 8, 1, 6, 2, 0x1d]);
    let cycle = peer.expect_frame(0x010c, &[2, 1]).await;
    peer.respond(0x810c, read, &[0, 2, 1, 3, 0]);
    peer.respond(0x810c, cycle, &[0, 2, 1, 6, 0]);
    let mut map = GestureMap::default();
    map.normal[0][1] = Some(6);
    map.normal[1][3] = Some(8);
    map.calls[0][1] = Some(0x1d);
    map.cycle = Some(6);
    rig.wait_gestures(GestureStatus::Ready(map)).await;

    rig.commands.send(Command::ReadGestures).await.unwrap();
    let read = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read, &[0, 1, 1, 1, 2, 6]);
    let mut updated = GestureMap::default();
    updated.normal[0][1] = Some(6);
    rig.wait_gestures(GestureStatus::Ready(updated)).await;
    assert!(peer.writes.is_empty());

    rig.commands.send(Command::Disconnect).await.unwrap();
    assert_eq!(
        rig.wait_for(Phase::Idle).await.gestures,
        GestureStatus::Idle
    );
    let mut second = rig.open(PRIMARY).await;
    second.reply();
    rig.wait_for(Phase::Connected).await;
    second.expect_placement().await;
    rig.commands.send(Command::ReadGestures).await.unwrap();
    let id = second.expect_frame(0x0103, &[]).await;
    second.report_product(id, 0x030201).await;
    rig.wait_gestures(GestureStatus::Unsupported).await;
    assert!(second.writes.is_empty());
}

#[tokio::test]
async fn standard_free4_keeps_assignments_when_cycle_is_missing_or_invalid() {
    let (mut rig, mut peer) = Rig::connected().await;
    let mut map = GestureMap::default();
    map.normal[1][3] = Some(8);
    for first in [true, false] {
        rig.commands.send(Command::ReadGestures).await.unwrap();
        if first {
            let id = peer.expect_frame(0x0103, &[]).await;
            peer.report_product(id, 0x068c10).await;
        }
        let read = peer.expect_frame(0x0108, &[]).await;
        peer.respond(0x8108, read, &[0, 1, 2, 1, 4, 8]);
        let cycle = peer.expect_frame(0x010c, &[2, 1]).await;
        if !first {
            peer.respond(0x810c, cycle, &[1]);
        }
        rig.wait_gestures(GestureStatus::Ready(map)).await;
        peer.respond(0x810c, cycle, &[0, 2, 1, 6, 0]);
    }
}

#[tokio::test]
async fn gesture_table_timeout_rejects_late_and_invalid_replies() {
    let (mut rig, mut peer) = Rig::connected().await;
    rig.commands.send(Command::ReadGestures).await.unwrap();
    let id = peer.expect_frame(0x0103, &[]).await;
    peer.report_product(id, 0x06c010).await;
    let read = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read + 1, &[0, 1, 1, 1, 2, 6]);
    rig.wait_gestures(GestureStatus::Failed).await;
    rig.commands.send(Command::ReadGestures).await.unwrap();
    let retry = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read, &[0, 1, 1, 1, 2, 6]);
    peer.respond(0x8108, retry, &[1]);
    rig.wait_gestures(GestureStatus::Failed).await;
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn concurrent_gestures_anc_eq_and_battery_use_independent_replies() {
    let (mut rig, mut peer) = Rig::connected().await;
    for command in [
        Command::ReadGestures,
        Command::ReadAnc,
        Command::ReadEq,
        Command::Refresh,
    ] {
        rig.commands.send(command).await.unwrap();
    }
    let gestures_id = peer.expect_frame(0x0103, &[]).await;
    let anc_id = peer.expect_frame(0x0103, &[]).await;
    let eq_id = peer.expect_frame(0x0103, &[]).await;
    assert_ne!(gestures_id, anc_id);
    assert_ne!(gestures_id, eq_id);
    peer.expect_query().await;
    peer.report_product(anc_id, 0x06c010).await;
    let anc = peer.expect_frame(0x010c, &[1, 1]).await;
    peer.respond(0x8103, eq_id, &[0, 0x10, 0xc0, 6]);
    peer.report_firmware().await;
    let eq = peer.expect_frame(0x010f, &[]).await;
    peer.respond(0x8103, gestures_id, &[0, 0x10, 0xc0, 6]);
    let read = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read, &[0, 1, 1, 1, 4, 8]);
    let cycle = peer.expect_frame(0x010c, &[2, 1]).await;
    assert_ne!(cycle, anc);
    peer.reply();
    peer.expect_placement().await;
    peer.respond(0x810c, cycle, &[0, 2, 1, 6, 0]);
    let mut map = GestureMap::default();
    map.normal[0][3] = Some(8);
    map.cycle = Some(6);
    rig.wait_gestures(GestureStatus::Ready(map)).await;
    assert_eq!(rig.states.borrow().anc, AncStatus::Reading);
    assert_eq!(rig.states.borrow().eq, EqStatus::Reading);
    assert!(!rig.states.borrow().refreshing);
    peer.respond(0x810f, eq, &[0, 3]);
    peer.respond(0x810c, anc, &[0, 1, 1, 0x10, 0]);
    rig.wait_eq(EqStatus::Ready(3)).await;
    rig.wait_anc(AncStatus::Ready(AncMode::Deep)).await;
    assert_eq!(rig.states.borrow().gestures, GestureStatus::Ready(map));
    assert!(peer.writes.is_empty());
}

// Free4 capture with independent left single-tap and right double-tap values.
fn table(left: u8, right: u8) -> [u8; 74] {
    [
        0, 18, 1, 1, 1, left, 1, 1, 2, 6, 1, 1, 3, 5, 1, 1, 4, 8, 1, 1, 6, 0, 1, 1, 5, 7, 2, 1, 1,
        0, 2, 1, 2, right, 2, 1, 3, 5, 2, 1, 4, 8, 2, 1, 6, 0, 2, 1, 5, 7, 1, 6, 2, 0x1d, 1, 6, 3,
        0, 1, 6, 6, 0x1c, 2, 6, 2, 0x1d, 2, 6, 3, 0, 2, 6, 6, 0x1c,
    ]
}

fn bindings(left: u8, right: u8, cycle: u32) -> GestureMap {
    GestureMap {
        normal: [
            [left, 6, 5, 8, 7, 0].map(Some),
            [0, right, 5, 8, 7, 0].map(Some),
        ],
        calls: [[None, Some(29), Some(0), None, None, Some(28)]; 2],
        cycle: Some(cycle),
    }
}

fn bind(side: u8, action: u8, function: u8) -> Command {
    Command::SetGesture(GestureChange::Binding {
        side,
        group: 1,
        action,
        function,
    })
}

impl Peer {
    async fn report_gestures(&mut self, left: u8, right: u8, cycle: u16) {
        let read = self.expect_frame(0x0108, &[]).await;
        self.respond(0x8108, read, &table(left, right));
        let seq = self.expect_frame(0x010c, &[2, 1]).await;
        let [lo, hi] = cycle.to_le_bytes();
        self.respond(0x810c, seq, &[0, 2, 1, lo, hi]);
    }

    async fn expect_binding(&mut self, before: [u8; 74], after: [u8; 74]) -> u8 {
        let fresh = self.expect_frame(0x0108, &[]).await;
        self.respond(0x8108, fresh.wrapping_sub(1), &after);
        self.respond(0x8108, fresh, &before);
        self.expect_frame(0x0401, &after[1..]).await
    }
}

impl Rig {
    async fn gestures_ready() -> (Self, Peer) {
        let (mut rig, mut peer) = Self::connected().await;
        rig.commands.send(bind(1, 1, 1)).await.unwrap();
        rig.commands.send(Command::ReadGestures).await.unwrap();
        let id = peer.expect_frame(0x0103, &[]).await;
        peer.report_product(id, 0x06c010).await;
        peer.report_gestures(0, 6, 6).await;
        rig.wait_gestures(GestureStatus::Ready(bindings(0, 6, 6)))
            .await;
        (rig, peer)
    }
}

#[tokio::test]
async fn left_single_tap_play_pause_and_restore_preserve_other_bindings() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    for (old, new) in [(0, 1), (1, 0)] {
        rig.commands.send(bind(1, 1, new)).await.unwrap();
        let set = peer.expect_binding(table(old, 6), table(new, 6)).await;
        rig.wait_gestures(GestureStatus::Applying(bindings(old, 6, 6)))
            .await;
        assert!(rig.states.borrow().gestures.confirmed().is_none());
        let ack = Instant::now();
        peer.respond(0x8401, set, &[0]);
        // The delayed verification does not block battery refresh. Another
        // command while the write is pending must not start a transaction.
        rig.commands.send(bind(2, 2, 5)).await.unwrap();
        rig.commands.send(Command::ReadGestures).await.unwrap();
        rig.commands.send(Command::Refresh).await.unwrap();
        peer.expect_query().await;
        peer.reply();
        peer.expect_placement().await;
        assert!(rig.states.borrow().gestures.busy());
        peer.report_gestures(new, 6, 6).await;
        assert!(ack.elapsed() >= Duration::from_millis(400));
        rig.wait_gestures(GestureStatus::Ready(bindings(new, 6, 6)))
            .await;
    }
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn right_binding_verifies_the_other_ear_and_uses_actual_map_after_mismatch() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    rig.commands.send(bind(2, 2, 5)).await.unwrap();
    let set = peer.expect_binding(table(0, 6), table(0, 5)).await;
    peer.respond(0x8401, set, &[0]);
    peer.report_gestures(1, 5, 6).await;
    rig.wait_gestures(GestureStatus::Mismatch(bindings(1, 5, 6)))
        .await;
    rig.commands.send(bind(2, 2, 6)).await.unwrap();
    let restore = peer.expect_binding(table(1, 5), table(1, 6)).await;
    peer.respond(0x8401, restore, &[0]);
    peer.report_gestures(1, 6, 6).await;
    rig.wait_gestures(GestureStatus::Ready(bindings(1, 6, 6)))
        .await;
}

#[tokio::test]
async fn stale_call_binding_aborts_the_whole_table_write() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    rig.commands.send(bind(1, 1, 1)).await.unwrap();
    let fresh = peer.expect_frame(0x0108, &[]).await;
    let mut raw = table(0, 6);
    *raw.last_mut().unwrap() = 0;
    peer.respond(0x8108, fresh, &raw);
    let cycle = peer.expect_frame(0x010c, &[2, 1]).await;
    peer.respond(0x810c, cycle, &[0, 2, 1, 7, 0]);
    let mut actual = bindings(0, 6, 7);
    actual.calls[1][5] = Some(0);
    rig.wait_gestures(GestureStatus::Mismatch(actual)).await;
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn stale_cycle_cannot_overwrite_a_phone_change() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    rig.commands
        .send(Command::SetGesture(GestureChange::Cycle(7)))
        .await
        .unwrap();
    let seq = peer.expect_frame(0x010c, &[2, 1]).await;
    peer.respond(0x810c, seq, &[0, 2, 1, 6, 8]);
    peer.report_gestures(0, 6, 0x806).await;
    rig.wait_gestures(GestureStatus::Mismatch(bindings(0, 6, 0x806)))
        .await;
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn lost_hold_cycle_ack_only_triggers_a_read_and_preserves_anc() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    rig.commands
        .send(Command::SetGesture(GestureChange::Cycle(0x806)))
        .await
        .unwrap();
    let seq = peer.expect_frame(0x010c, &[2, 1]).await;
    peer.respond(0x810c, seq, &[0, 2, 1, 6, 0]);
    let set = peer.expect_frame(0x0404, &[2, 1, 6, 8]).await;
    peer.respond(0x8401, set, &[0]);
    peer.respond(0x8404, set.wrapping_sub(1), &[0]);
    peer.report_gestures(0, 6, 0x806).await;
    rig.wait_gestures(GestureStatus::Ready(bindings(0, 6, 0x806)))
        .await;
    assert_eq!(rig.states.borrow().anc, AncStatus::Idle);
    assert!(peer.writes.is_empty());
}

#[tokio::test]
async fn known_cycle_missing_after_a_write_blocks_changes_until_a_fresh_read() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    rig.commands
        .send(Command::SetGesture(GestureChange::Cycle(7)))
        .await
        .unwrap();
    let seq = peer.expect_frame(0x010c, &[2, 1]).await;
    peer.respond(0x810c, seq, &[0, 2, 1, 6, 0]);
    let set = peer.expect_frame(0x0404, &[2, 1, 7]).await;
    peer.respond(0x8404, set, &[0]);
    let read = peer.expect_frame(0x0108, &[]).await;
    peer.respond(0x8108, read, &table(0, 6));
    let cycle = peer.expect_frame(0x010c, &[2, 1]).await;
    rig.wait_gestures(GestureStatus::Unconfirmed).await;
    peer.respond(0x810c, cycle, &[0, 2, 1, 7, 0]);
    rig.commands
        .send(Command::SetGesture(GestureChange::Cycle(6)))
        .await
        .unwrap();
    rig.commands.send(Command::ReadGestures).await.unwrap();
    peer.report_gestures(0, 6, 7).await;
    rig.wait_gestures(GestureStatus::Ready(bindings(0, 6, 7)))
        .await;
}

#[tokio::test]
async fn invalid_gestures_and_cancelled_preflight_cannot_write_or_cross_connections() {
    let (mut rig, mut peer) = Rig::gestures_ready().await;
    for invalid in [
        bind(1, 1, 0),
        bind(1, 1, 6),
        bind(2, 4, 0),
        Command::SetGesture(GestureChange::Cycle(0)),
    ] {
        rig.commands.send(invalid).await.unwrap();
    }
    rig.commands.send(Command::Refresh).await.unwrap();
    peer.expect_query().await;
    peer.reply();
    peer.expect_placement().await;
    rig.commands.send(bind(1, 1, 1)).await.unwrap();
    let stale = peer.expect_frame(0x0108, &[]).await;
    rig.commands.send(Command::Disconnect).await.unwrap();
    rig.wait_for(Phase::Idle).await;
    let _ = peer.packets.send(request(0x8108, stale, &table(0, 6)));
    assert!(timeout(LIMIT, peer.writes.recv()).await.unwrap().is_none());
    let mut second = rig.open(PRIMARY).await;
    second.reply();
    rig.wait_for(Phase::Connected).await;
    second.expect_placement().await;
    rig.commands.send(bind(1, 1, 1)).await.unwrap();
    rig.commands.send(Command::ReadGestures).await.unwrap();
    second.expect_frame(0x0103, &[]).await;
}
