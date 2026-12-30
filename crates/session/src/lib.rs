//! Device sessions and UI-independent state.
//!
//! The Tokio task is the only owner of visible state. Each scan or socket has
//! its own blocking worker and event channel. Dropping the receiver cancels
//! the job and makes late results from an old connection unreachable.

#![forbid(unsafe_code)]

pub use buds_protocol::{
    AncMode, Battery, DualDevice, EarPosition, EqProfile, Feature, FindTarget, GestureChange,
    GestureMap, Level, MoreChange, MoreSettings, Placement, find_target,
};
pub use buds_transport::{Device, System, Transport};

use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

mod presence;
mod worker;
use worker::{Event, Job, Worker};

const PRIMARY: u128 = 0x0000079a_d102_11e1_9b23_00025b00a5a5;
const ALTERNATE: u128 = 0x00001107_d102_11e1_9b23_00025b00a5a5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Scan,
    Connect(u64),
    /// Follow the last successful address while the system reports it online.
    AutoConnect(Option<u64>),
    Refresh,
    ReadAnc,
    ReadEq,
    ReadGestures,
    ReadMore,
    CheckFind,
    /// Only after the user confirmed the displayed sensor combination.
    StartFind(FindTarget),
    StopFind,
    SetMore(MoreChange),
    SetGesture(GestureChange),
    SetEq(u8),
    SetAnc(AncMode),
    Disconnect,
    Shutdown,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Scanning,
    #[default]
    Idle,
    Connecting,
    Connected,
    Error,
}

/// A target is pending until the earphones report the actual selected mode.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AncStatus {
    #[default]
    Idle,
    Reading,
    Applying(AncMode),
    Ready(AncMode),
    Unsupported,
    Failed,
    Mismatch(AncMode),
    Unconfirmed,
}

impl AncStatus {
    pub fn confirmed(self) -> Option<AncMode> {
        match self {
            Self::Ready(mode) | Self::Mismatch(mode) => Some(mode),
            _ => None,
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, Self::Reading | Self::Applying(_))
    }
}

/// The preset ID is reported by the earphones, including the valid value 0.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum EqStatus {
    #[default]
    Idle,
    Reading,
    Applying(u8),
    Ready(u8),
    Unsupported,
    Failed,
    Mismatch(u8),
    Unconfirmed,
}

impl EqStatus {
    pub fn confirmed(self) -> Option<u8> {
        match self {
            Self::Ready(slot) | Self::Mismatch(slot) => Some(slot),
            _ => None,
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, Self::Reading | Self::Applying(_))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GestureStatus {
    #[default]
    Idle,
    Reading,
    /// Show the last confirmed assignments until the full readback arrives.
    Applying(GestureMap),
    Ready(GestureMap),
    Unsupported,
    Failed,
    Mismatch(GestureMap),
    Unconfirmed,
}

impl GestureStatus {
    pub fn confirmed(self) -> Option<GestureMap> {
        match self {
            Self::Ready(map) | Self::Mismatch(map) => Some(map),
            _ => None,
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, Self::Reading | Self::Applying(_))
    }
}

/// Settings missing from a partial read stay unknown. An unconfirmed write
/// requires a manual refresh, even if the earphones later send a push.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MoreStatus {
    #[default]
    Idle,
    Reading,
    Applying(MoreChange),
    Ready,
    Unsupported,
    Failed,
    Mismatch,
    Unconfirmed,
}

impl MoreStatus {
    pub fn busy(self) -> bool {
        matches!(self, Self::Reading | Self::Applying(_))
    }

    pub fn can_edit(self) -> bool {
        matches!(self, Self::Ready | Self::Mismatch)
    }
}

/// Checking is read-only. Starting includes an independent placement check
/// immediately before the start command; only a matching ACK means Ringing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FindStatus {
    #[default]
    Idle,
    Checking,
    Blocked,
    Starting,
    Ringing,
    Stopping,
    Stopped,
    Failed,
    Unconfirmed,
}

impl FindStatus {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Starting | Self::Ringing | Self::Stopping
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub phase: Phase,
    pub active: Option<u64>,
    /// Idle and awaiting the system Bluetooth connection to this device.
    pub waiting_for: Option<u64>,
    /// Raw 24-bit product ID, independent of support for audio controls.
    pub product_id: Option<u32>,
    /// Device-reported color ID. Zero is a valid value, missing is unknown.
    pub color_id: Option<u8>,
    pub battery: Battery,
    pub placement: Placement,
    pub anc: AncStatus,
    pub eq: EqStatus,
    pub eq_profile: EqProfile,
    pub gestures: GestureStatus,
    pub more: MoreSettings,
    pub more_status: MoreStatus,
    pub find: FindStatus,
    pub updated: Option<SystemTime>,
    pub detail: String,
    pub refreshing: bool,
}

#[derive(Clone, Copy)]
struct Timing {
    connect: Duration,
    response: Duration,
    poll: Duration,
    presence: Duration,
}

const TIMING: Timing = Timing {
    connect: Duration::from_secs(6),
    response: Duration::from_secs(4),
    poll: Duration::from_secs(60),
    presence: Duration::from_secs(5),
};

/// Start on a Tokio runtime. Only enumerate until the user selects a device.
/// Dropping all command senders or all state receivers stops the session.
pub fn start(transport: impl Transport) -> (mpsc::Sender<Command>, watch::Receiver<State>) {
    start_with(transport, TIMING)
}

fn start_with(
    transport: impl Transport,
    timing: Timing,
) -> (mpsc::Sender<Command>, watch::Receiver<State>) {
    let mut session = Session {
        transport: Arc::new(transport),
        timing,
        state: State::default(),
        worker: None,
        follow: None,
    };
    session.scan();
    let (commands, mut incoming) = mpsc::channel(16);
    let (states, receiver) = watch::channel(session.state.clone());
    tokio::spawn(async move {
        loop {
            let probe_at = session.next_probe();
            tokio::select! {
                biased;
                _ = states.closed() => break,
                command = incoming.recv() => match command {
                    None | Some(Command::Shutdown) => {
                        session.stop(Phase::Idle, "已停止");
                        let _ = states.send(session.state);
                        break;
                    }
                    Some(command) => session.command(command),
                },
                event = worker::next(&mut session.worker) => {
                    if session.probing() {
                        if !session.finish_probe(event) {
                            continue;
                        }
                    } else {
                        session.event(event);
                    }
                }
                _ = presence::wait(probe_at) => {
                    session.probe();
                    continue;
                }
            }
            session.state.waiting_for = session.waiting_for();
            if states.send(session.state.clone()).is_err() {
                break;
            }
        }
    });
    (commands, receiver)
}

struct Session {
    transport: Arc<dyn Transport>,
    timing: Timing,
    state: State,
    worker: Option<Worker>,
    follow: Option<presence::Follow>,
}

impl Session {
    fn schedule_poll(&mut self) {
        // The open case is when docking and charge state can change quickly.
        let interval = if self.state.placement.lid_open == Some(true) {
            self.timing.poll.min(Duration::from_secs(10))
        } else {
            self.timing.poll
        };
        if let Some(worker) = &mut self.worker {
            worker.deadline = Instant::now() + interval;
        }
    }

    fn stop(&mut self, phase: Phase, detail: &str) {
        self.worker = None;
        self.state = State {
            devices: std::mem::take(&mut self.state.devices),
            phase,
            detail: detail.into(),
            ..State::default()
        };
    }

    fn scan(&mut self) {
        self.stop(Phase::Scanning, "正在读取已配对的蓝牙设备");
        self.worker = Some(Worker::launch(
            self.transport.clone(),
            Job::Scan,
            Duration::from_secs(12),
        ));
    }

    fn connect(&mut self, address: u64, service: u128) {
        let detail = if service == PRIMARY {
            "正在连接耳机"
        } else {
            "正在尝试备用蓝牙服务"
        };
        self.stop(Phase::Connecting, detail);
        self.state.active = Some(address);
        self.worker = Some(Worker::launch(
            self.transport.clone(),
            Job::Link(address, service),
            self.timing.connect,
        ));
    }

    fn refresh(&mut self) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        if self.state.refreshing {
            return;
        }
        if worker.query().is_err() {
            self.failed("无法发送电量请求，请重新连接");
            return;
        }
        worker.deadline = Instant::now() + self.timing.response;
        self.state.refreshing = true;
        self.state.detail = "正在读取耳机电量".into();
    }

    fn command(&mut self, command: Command) {
        let idle = matches!(self.state.phase, Phase::Idle | Phase::Error);
        match command {
            Command::AutoConnect(target) => self.set_auto_connect(target),
            Command::Scan if idle => self.scan(),
            Command::Connect(address) if idle => {
                self.pause_auto_connect();
                if self.state.devices.iter().any(|d| d.address == address) {
                    self.connect(address, PRIMARY);
                } else {
                    self.stop(Phase::Error, "未找到所选设备，请刷新设备列表");
                }
            }
            Command::Refresh if self.state.phase == Phase::Connected => self.refresh(),
            Command::CheckFind => self.find(worker::FindAction::Check),
            Command::StartFind(target) => self.find(worker::FindAction::Start(target)),
            Command::StopFind => self.find(worker::FindAction::Stop),
            Command::ReadAnc => self.anc(None),
            Command::ReadEq => self.eq(None),
            Command::ReadGestures => self.gestures(None),
            Command::ReadMore => self.more(None),
            Command::SetMore(change) => self.more(Some(change)),
            Command::SetGesture(change) => self.gestures(Some(change)),
            Command::SetEq(slot) => self.eq(Some(slot)),
            Command::SetAnc(target) => self.anc(Some(target)),
            Command::Disconnect => {
                self.pause_auto_connect();
                self.stop(Phase::Idle, "已断开连接");
            }
            _ => {}
        }
    }

    fn find(&mut self, action: worker::FindAction) {
        use worker::FindAction;
        if self.state.phase != Phase::Connected {
            return;
        }
        let status = self.state.find;
        let locked = status.active() || status == FindStatus::Unconfirmed;
        let next = match action {
            FindAction::Stop if locked && status != FindStatus::Stopping => FindStatus::Stopping,
            FindAction::Stop => return,
            _ if locked => return,
            _ if !self.state.more_status.can_edit() => {
                self.state.find = FindStatus::Failed;
                return;
            }
            FindAction::Check => FindStatus::Checking,
            FindAction::Start(target) if find_target(self.state.placement) == Some(target) => {
                FindStatus::Starting
            }
            FindAction::Start(_) => {
                self.state.find = FindStatus::Blocked;
                return;
            }
        };
        self.state.find = if self.worker.as_mut().is_some_and(|w| w.request_find(action)) {
            next
        } else if next == FindStatus::Stopping {
            FindStatus::Unconfirmed
        } else {
            FindStatus::Failed
        };
    }

    fn more(&mut self, change: Option<MoreChange>) {
        if self.state.find.active() || self.state.find == FindStatus::Unconfirmed {
            return;
        }
        if self.state.phase != Phase::Connected || self.state.more_status.busy() {
            return;
        }
        if let Some(change) = change
            && (!self.state.more_status.can_edit() || !change.allowed(&self.state.more))
        {
            return;
        }
        self.state.more_status = if self
            .worker
            .as_ref()
            .is_some_and(|w| w.request_more(change).is_ok())
        {
            change.map_or(MoreStatus::Reading, MoreStatus::Applying)
        } else {
            MoreStatus::Failed
        };
    }

    fn gestures(&mut self, change: Option<GestureChange>) {
        if self.state.phase != Phase::Connected || self.state.gestures.busy() {
            return;
        }
        let pending = match change {
            Some(change) => {
                let Some(current) = self.state.gestures.confirmed() else {
                    return;
                };
                if change.apply(current).is_none() {
                    return;
                }
                GestureStatus::Applying(current)
            }
            None => GestureStatus::Reading,
        };
        self.state.gestures = if self
            .worker
            .as_ref()
            .is_some_and(|w| w.request_gestures(change).is_ok())
        {
            pending
        } else {
            GestureStatus::Failed
        };
    }

    fn eq(&mut self, target: Option<u8>) {
        if self.state.phase != Phase::Connected || self.state.eq.busy() {
            return;
        }
        if let Some(slot) = target
            && (!self.state.eq_profile.allows(slot)
                || self
                    .state
                    .eq
                    .confirmed()
                    .is_none_or(|current| current == slot))
        {
            return;
        }
        self.state.eq = if self
            .worker
            .as_ref()
            .is_some_and(|w| w.request_eq(target).is_ok())
        {
            target.map_or(EqStatus::Reading, EqStatus::Applying)
        } else {
            EqStatus::Failed
        };
    }

    fn anc(&mut self, target: Option<AncMode>) {
        if self.state.phase != Phase::Connected || self.state.anc.busy() {
            return;
        }
        if let Some(mode) = target
            && self
                .state
                .anc
                .confirmed()
                .is_none_or(|current| current == mode)
        {
            return;
        }
        self.state.anc = if self
            .worker
            .as_ref()
            .is_some_and(|w| w.request_anc(target).is_ok())
        {
            target.map_or(AncStatus::Reading, AncStatus::Applying)
        } else {
            AncStatus::Failed
        };
    }

    fn failed(&mut self, reason: &str) {
        // Switching services is only safe before the first battery report.
        if self.state.phase == Phase::Connecting
            && let Some(Job::Link(address, PRIMARY)) = self.worker.as_ref().map(|w| w.job)
        {
            self.connect(address, ALTERNATE);
        } else {
            self.link_lost();
            self.stop(Phase::Error, reason);
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Devices(devices) => {
                let detail = if devices.is_empty() {
                    "未找到已配对设备，请先在系统蓝牙设置中配对"
                } else {
                    "请选择要连接的耳机"
                };
                self.stop(Phase::Idle, detail);
                self.state.devices = presence::sorted(devices);
            }
            Event::Opened => self.refresh(),
            Event::Product(id) => self.state.product_id = Some(id),
            Event::Color(id) => self.state.color_id = Some(id),
            Event::Anc(status) => self.state.anc = status,
            Event::Eq(status) => self.state.eq = status,
            Event::EqProfile(profile) => self.state.eq_profile = profile,
            Event::Gestures(status) => self.state.gestures = status,
            Event::Find(id, status) => {
                if self.worker.as_ref().is_some_and(|w| w.find_id == id) {
                    self.state.find = status;
                }
            }
            Event::More(status, settings) => {
                self.state.more_status = status;
                self.state.more = settings;
            }
            Event::MorePush(settings) => {
                // A queued push cannot complete a refresh or a pending write.
                if self.state.more_status.can_edit() {
                    self.state.more = settings;
                }
            }
            Event::AncPush(mode) => {
                if self.state.anc.confirmed().is_some() {
                    self.state.anc = AncStatus::Ready(mode);
                }
            }
            Event::Reading(battery) => {
                if self.state.phase == Phase::Connecting {
                    self.link_established();
                }
                let available = battery != Battery::default();
                self.state.battery = battery;
                self.state.updated = available.then(SystemTime::now);
                self.state.phase = Phase::Connected;
                self.state.refreshing = false;
                self.state.detail = if available {
                    "电量已更新"
                } else {
                    "耳机暂未上报电量"
                }
                .into();
                self.schedule_poll();
            }
            Event::Placement(value) => {
                let previous = self.state.placement;
                self.state.placement = value;
                if self.state.phase == Phase::Connected && !self.state.refreshing {
                    if previous.lid_open != value.lid_open {
                        self.schedule_poll();
                    }
                    // The Free4 can push position without a battery notification.
                    // Read once after a real docking transition, not on every push.
                    let dock_changed = |old, now| {
                        matches!((old, now), (Some(a), Some(b))
                            if (a == EarPosition::InCase) != (b == EarPosition::InCase))
                    };
                    if (dock_changed(previous.left, value.left)
                        || dock_changed(previous.right, value.right))
                        && let Some(worker) = &mut self.worker
                    {
                        worker.deadline =
                            worker.deadline.min(Instant::now() + Duration::from_secs(1));
                    }
                }
            }
            Event::Failed(reason) => self.failed(&reason),
            Event::Timer if self.state.refreshing => {
                self.failed("读取电量超时，请确认耳机在线后重试")
            }
            Event::Timer => match self.state.phase {
                Phase::Connected => self.refresh(),
                Phase::Scanning => self.failed("读取设备列表超时，请检查系统蓝牙"),
                _ => self.failed("连接超时，请确认耳机在线后重试"),
            },
        }
    }
}

#[cfg(test)]
mod tests;
