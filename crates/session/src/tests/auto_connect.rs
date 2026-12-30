use super::*;
use std::thread;

const PRESENCE: Duration = Duration::from_millis(30);
// Each enumeration waits for the test to report absent, offline or online.
type Probe = sync::Sender<Option<bool>>;

struct WatchedRadio {
    radio: Radio,
    probes: mpsc::UnboundedSender<Probe>,
    runtime_thread: thread::ThreadId,
}

impl Transport for WatchedRadio {
    fn paired(&self) -> io::Result<Vec<Device>> {
        assert_ne!(thread::current().id(), self.runtime_thread);
        let (reply, status) = sync::channel();
        self.probes
            .send(reply)
            .map_err(|_| io::ErrorKind::Interrupted)?;
        let online = status
            .recv_timeout(LIMIT)
            .map_err(|_| io::ErrorKind::TimedOut)?;
        let mut devices = self.radio.paired()?;
        let mut target = devices.pop().unwrap();
        // Keep a second, online pair with the same name ahead of the target.
        devices.push(Device {
            name: target.name.clone(),
            connected: true,
            address: ADDRESS + 1,
        });
        if let Some(online) = online {
            target.connected = online;
            devices.push(target);
        }
        Ok(devices)
    }

    fn connect(&self, address: u64, service: u128, timeout: Duration) -> io::Result<Box<dyn Link>> {
        self.radio.connect(address, service, timeout)
    }
}

struct Watcher {
    rig: Rig,
    probes: mpsc::UnboundedReceiver<Probe>,
}

impl Watcher {
    async fn new() -> Self {
        let (radio, attempts) = mpsc::unbounded_channel();
        let (probes, mut incoming) = mpsc::unbounded_channel();
        let (commands, states) = start_with(
            WatchedRadio {
                radio: Radio(radio),
                probes,
                runtime_thread: thread::current().id(),
            },
            Timing {
                presence: PRESENCE,
                ..TIMING
            },
        );
        let mut rig = Rig {
            commands,
            states,
            attempts,
        };
        // Complete the one visible startup scan before enabling the watcher.
        let startup = timeout(LIMIT, incoming.recv()).await.unwrap().unwrap();
        startup.send(Some(false)).unwrap();
        rig.wait_for(Phase::Idle).await;
        rig.commands
            .send(Command::AutoConnect(Some(ADDRESS)))
            .await
            .unwrap();
        Self {
            rig,
            probes: incoming,
        }
    }

    async fn probe(&mut self) -> Probe {
        let probe = tokio::select! {
            _ = self.rig.attempts.recv() => panic!("connected before observing the target online"),
            probe = timeout(LIMIT, self.probes.recv()) => probe.unwrap().unwrap(),
        };
        // The worker is blocked until the test responds, so a visible scan
        // cannot be masked by the subsequent completion notification.
        let state = self.rig.states.borrow();
        assert!(matches!(state.phase, Phase::Idle | Phase::Error));
        assert!(state.active.is_none());
        probe
    }

    async fn connect(&mut self) -> Peer {
        self.probe().await.send(Some(true)).unwrap();
        let mut peer = timeout(LIMIT, self.rig.attempts.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peer.service, PRIMARY);
        peer.open.send(()).unwrap();
        peer.expect_query().await;
        peer.reply();
        let state = self.rig.wait_for(Phase::Connected).await;
        assert_eq!(state.active, Some(ADDRESS));
        peer.expect_placement().await;
        peer
    }

    async fn expect_quiet(&mut self) {
        tokio::select! {
            _ = self.probes.recv() => panic!("unexpected presence check"),
            _ = self.rig.attempts.recv() => panic!("unexpected connection attempt"),
            _ = tokio::time::sleep(PRESENCE * 4) => {}
        }
    }
}

#[tokio::test]
async fn only_the_online_remembered_address_connects_and_stops_presence_checks() {
    let mut watcher = Watcher::new().await;
    watcher.probe().await.send(None).unwrap();
    watcher.probe().await.send(Some(false)).unwrap();
    let _peer = watcher.connect().await;
    watcher.expect_quiet().await;
    assert_eq!(watcher.rig.states.borrow().phase, Phase::Connected);
}

#[tokio::test]
async fn manual_disconnect_waits_for_an_offline_to_online_transition() {
    let mut watcher = Watcher::new().await;
    let first = watcher.connect().await;
    watcher
        .rig
        .commands
        .send(Command::Disconnect)
        .await
        .unwrap();
    watcher.rig.wait_for(Phase::Idle).await;
    drop(first);
    watcher.probe().await.send(Some(true)).unwrap();
    // A failed enumeration must not count as going offline.
    drop(watcher.probe().await);
    watcher.probe().await.send(Some(true)).unwrap();
    watcher.probe().await.send(Some(false)).unwrap();
    let _second = watcher.connect().await;
}

#[tokio::test]
async fn unexpected_eof_resumes_watching_for_the_same_headset() {
    let mut watcher = Watcher::new().await;
    drop(watcher.connect().await);
    watcher.probe().await.send(Some(false)).unwrap();
    let _second = watcher.connect().await;
}

#[tokio::test]
async fn disabling_cancels_an_automatic_attempt_but_keeps_a_live_link() {
    let mut watcher = Watcher::new().await;
    watcher.probe().await.send(Some(true)).unwrap();
    let pending = timeout(LIMIT, watcher.rig.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    watcher
        .rig
        .commands
        .send(Command::AutoConnect(None))
        .await
        .unwrap();
    watcher.rig.wait_for(Phase::Idle).await;
    drop(pending);
    watcher.expect_quiet().await;
    watcher
        .rig
        .commands
        .send(Command::AutoConnect(Some(ADDRESS)))
        .await
        .unwrap();
    let _peer = watcher.connect().await;
    watcher
        .rig
        .commands
        .send(Command::AutoConnect(None))
        .await
        .unwrap();
    watcher.expect_quiet().await;
    assert_eq!(watcher.rig.states.borrow().phase, Phase::Connected);
}

#[tokio::test]
async fn disabling_during_enumeration_ignores_a_late_online_result() {
    let mut watcher = Watcher::new().await;
    let pending = watcher.probe().await;
    let commands = &watcher.rig.commands;
    commands.send(Command::AutoConnect(None)).await.unwrap();
    // Wait until the single consumer has taken the disable command before
    // allowing the worker to finish. No UI update is required for this.
    drop(
        timeout(LIMIT, commands.reserve_many(commands.max_capacity()))
            .await
            .unwrap()
            .unwrap(),
    );
    pending.send(Some(true)).unwrap();
    watcher.expect_quiet().await;
    assert_eq!(watcher.rig.states.borrow().phase, Phase::Idle);
}
