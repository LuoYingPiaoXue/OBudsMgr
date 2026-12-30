//! All blocking platform calls live here. A late OS connect can finish after
//! cancellation, but it loses its event receiver and never issues a query.

use super::{
    AncMode, AncStatus, Battery, Device, EqProfile, EqStatus, FindStatus, GestureChange,
    GestureStatus, MoreChange, MoreSettings, MoreStatus, Transport,
};
use buds_protocol::{
    Decoder, Frame, Placement, artwork_product_id, color_id, color_request, request,
    update_battery, update_placement,
};
use buds_transport::Link;
use std::io::{self, ErrorKind};
use std::sync::{Arc, mpsc as sync};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

mod anc;
mod eq;
mod find;
pub(super) use find::Action as FindAction;
mod gestures;
mod more;

const FREE4_DYNAUDIO: u32 = 0x06c010;
const FREE4_STANDARD: u32 = 0x068c10;
// Separate sequence spaces so concurrent product queries are unambiguous.
// Battery and wearing queries use f0 and f2. Find uses f3 through ff.
const COLOR_SEQ: u8 = 0xf1;
const ANC_SEQ_MAX: u8 = 0x7f;
const EQ_SEQ_MAX: u8 = 0xbf;
const GESTURE_SEQ_MAX: u8 = 0xdf;
const MORE_SEQ_MAX: u8 = 0xef;

enum Request {
    Battery,
    Anc(Option<AncMode>),
    Eq(Option<u8>),
    Gestures(Option<GestureChange>),
    More(Option<MoreChange>),
}

#[derive(Clone, Copy)]
pub(super) enum Job {
    Scan,
    Link(u64, u128),
}

pub(super) enum Event {
    Devices(Vec<Device>),
    Opened,
    Reading(Battery),
    Placement(Placement),
    Product(u32),
    Color(u8),
    Anc(AncStatus),
    Eq(EqStatus),
    EqProfile(EqProfile),
    Gestures(GestureStatus),
    More(MoreStatus, MoreSettings),
    MorePush(MoreSettings),
    Find(u64, FindStatus),
    AncPush(AncMode),
    Failed(String),
    Timer,
}

pub(super) struct Worker {
    pub job: Job,
    pub deadline: Instant,
    events: mpsc::Receiver<Event>,
    requests: sync::SyncSender<Request>,
    // Stop requests must not get stuck behind unrelated queued work.
    find: sync::Sender<(u64, FindAction)>,
    pub find_id: u64,
}

impl Worker {
    pub fn launch(transport: Arc<dyn Transport>, job: Job, timeout: Duration) -> Self {
        let (sender, events) = mpsc::channel(8);
        let (requests, commands) = sync::sync_channel(5);
        let (find, actions) = sync::channel();
        let deadline = Instant::now() + timeout;
        // A failed thread creation also drops the sender. next() reports it.
        let _ = thread::Builder::new()
            .name("buds-io".into())
            .spawn(move || {
                let result = match job {
                    Job::Scan => transport.paired().map(|devices| {
                        let _ = sender.blocking_send(Event::Devices(devices));
                    }),
                    Job::Link(address, service) => transport
                        .connect(address, service, timeout)
                        .and_then(|mut link| {
                            let mut finder = find::Controller::new(actions);
                            let done = listen(&mut *link, &sender, commands, &mut finder);
                            // Also run on EOF, I/O failure and session cancellation.
                            finder.shutdown(&mut *link);
                            done
                        }),
                };
                if let Err(error) = result {
                    let reason = match (job, error.kind()) {
                        (_, ErrorKind::Unsupported) => error.to_string(),
                        // The BlueZ backend supplies localized, address-free diagnostics.
                        #[cfg(target_os = "linux")]
                        (_, _) if error.get_ref().is_some() => error.to_string(),
                        (Job::Scan, _) => "无法读取设备列表，请检查系统蓝牙".into(),
                        (
                            _,
                            ErrorKind::UnexpectedEof
                            | ErrorKind::ConnectionReset
                            | ErrorKind::BrokenPipe,
                        ) => "耳机已断开，请重新连接".into(),
                        _ => "无法与耳机通信，请确认耳机在线并退出其他耳机管理应用".into(),
                    };
                    let detail = match error.raw_os_error() {
                        Some(code) => format!("{reason}（系统错误 {code}）"),
                        None => reason,
                    };
                    let _ = sender.blocking_send(Event::Failed(detail));
                }
            });
        Self {
            job,
            deadline,
            events,
            requests,
            find,
            find_id: 0,
        }
    }

    pub fn request_find(&mut self, action: FindAction) -> bool {
        self.find_id = self.find_id.wrapping_add(1);
        self.find.send((self.find_id, action)).is_ok()
    }

    pub fn query(&self) -> Result<(), ()> {
        self.requests.try_send(Request::Battery).map_err(|_| ())
    }

    pub fn request_anc(&self, target: Option<AncMode>) -> Result<(), ()> {
        self.requests.try_send(Request::Anc(target)).map_err(|_| ())
    }

    pub fn request_eq(&self, target: Option<u8>) -> Result<(), ()> {
        self.requests.try_send(Request::Eq(target)).map_err(|_| ())
    }

    pub fn request_more(&self, change: Option<MoreChange>) -> Result<(), ()> {
        self.requests
            .try_send(Request::More(change))
            .map_err(|_| ())
    }

    pub fn request_gestures(&self, change: Option<GestureChange>) -> Result<(), ()> {
        self.requests
            .try_send(Request::Gestures(change))
            .map_err(|_| ())
    }
}

pub(super) async fn next(worker: &mut Option<Worker>) -> Event {
    let Some(worker) = worker else {
        return std::future::pending().await;
    };
    match timeout_at(worker.deadline, worker.events.recv()).await {
        Ok(Some(event)) => event,
        Ok(None) => Event::Failed("蓝牙任务意外结束，请重试".into()),
        Err(_) => Event::Timer,
    }
}

// Observe the first matching product reply on this link, regardless of which
// controller asked for it. Never use display metadata to enable a write.
enum Identity {
    NeedProduct,
    NeedColor,
    Complete,
}

impl Identity {
    fn receive(
        &mut self,
        link: &mut dyn Link,
        frame: &Frame,
        identifying: impl FnOnce(u8) -> bool,
    ) -> io::Result<Option<Event>> {
        match self {
            Self::NeedProduct if frame.cmd == 0x8103 && identifying(frame.seq) => {
                let Some(product) = artwork_product_id(frame) else {
                    return Ok(None);
                };
                // An optional read, never awaited or retried. Old devices may
                // ignore it entirely. Other queries continue immediately.
                link.write_all(&color_request(COLOR_SEQ))?;
                link.flush()?;
                *self = Self::NeedColor;
                Ok(Some(Event::Product(product)))
            }
            Self::NeedColor if frame.cmd == 0x810b && frame.seq == COLOR_SEQ => {
                *self = Self::Complete;
                Ok(color_id(frame).map(Event::Color))
            }
            _ => Ok(None),
        }
    }
}

fn listen(
    link: &mut dyn Link,
    events: &mpsc::Sender<Event>,
    queries: sync::Receiver<Request>,
    finder: &mut find::Controller,
) -> io::Result<()> {
    if events.blocking_send(Event::Opened).is_err() {
        return Ok(());
    }
    let Ok(Request::Battery) = queries.recv() else {
        return Ok(());
    };
    let mut anc = anc::Controller::default();
    let mut eq = eq::Controller::default();
    let mut gestures = gestures::Controller::default();
    let mut more = more::Controller::default();
    let mut identity = Identity::NeedProduct;
    let mut decoder = Decoder::default();
    let mut buf = [0; 1024];
    let query = request(0x0106, 0xf0, &[]);
    let location_query = request(0x0109, 0xf2, &[]);
    let mut levels = Battery::default();
    let mut placement = Placement::default();
    let mut awaiting_battery = false;
    let mut location_deadline = None;
    let mut next = Some(Request::Battery);
    while !events.is_closed() {
        if location_deadline.is_some_and(|end| Instant::now() >= end) {
            // Position reporting is optional. Losing it does not invalidate battery data.
            location_deadline = None;
            finder.unsafe_position(link)?;
            if placement != Placement::default() {
                placement = Placement::default();
                if events.blocking_send(Event::Placement(placement)).is_err() {
                    return Ok(());
                }
            }
        }
        // Apply cancellations and all decoded wear events before starting.
        if let Some(event) = finder.tick(link, placement, events)?
            && events.blocking_send(event).is_err()
        {
            return Ok(());
        }
        for event in [
            anc.expire(link)?,
            eq.expire(link)?,
            gestures.expire(link)?,
            more.expire(link)?,
        ]
        .into_iter()
        .flatten()
        {
            if events.blocking_send(event).is_err() {
                return Ok(());
            }
        }
        match next.take().or_else(|| queries.try_recv().ok()) {
            Some(Request::Battery) => {
                awaiting_battery = true;
                link.write_all(&query)?;
                link.flush()?;
            }
            Some(Request::Anc(target)) => anc.start(link, target)?,
            Some(Request::More(change)) => {
                if let Some(event) = more.start(link, change)?
                    && events.blocking_send(event).is_err()
                {
                    return Ok(());
                }
            }
            Some(Request::Gestures(change)) => {
                if let Some(event) = gestures.start(link, change)?
                    && events.blocking_send(event).is_err()
                {
                    return Ok(());
                }
            }
            Some(Request::Eq(target)) => {
                if let Some(event) = eq.start(link, target)?
                    && events.blocking_send(event).is_err()
                {
                    return Ok(());
                }
            }
            None => {}
        }
        match link.read(&mut buf) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                for frame in decoder.push(&buf[..n]) {
                    finder.receive(link, placement, &frame)?;
                    if let Some(value) = update_battery(levels, &frame) {
                        levels = value;
                        if events.blocking_send(Event::Reading(levels)).is_err() {
                            return Ok(());
                        }
                        // Only query placement after a valid battery reply. Never
                        // interpret a wear notification as a successful connection.
                        if awaiting_battery && frame.cmd == 0x8106 && !events.is_closed() {
                            awaiting_battery = false;
                            link.write_all(&location_query)?;
                            link.flush()?;
                            location_deadline = Some(Instant::now() + Duration::from_secs(2));
                        }
                    } else if let Some(value) = update_placement(placement, &frame) {
                        location_deadline = None;
                        placement = value;
                        if events.blocking_send(Event::Placement(placement)).is_err() {
                            return Ok(());
                        }
                    } else if !events.is_closed() {
                        if let Some(event) = identity.receive(link, &frame, |seq| {
                            anc.identifying(seq)
                                || eq.identifying(seq)
                                || gestures.identifying(seq)
                                || more.identifying(seq)
                        })? && events.blocking_send(event).is_err()
                        {
                            return Ok(());
                        }
                        let event = if frame.cmd == 0x0503
                            || (frame.cmd == 0x0204 && matches!(frame.payload.first(), Some(5 | 6)))
                        {
                            more.push(&frame)
                        } else if frame.cmd == 0x0204 || frame.seq <= ANC_SEQ_MAX {
                            anc.receive(link, &frame)?
                        } else if frame.seq <= EQ_SEQ_MAX {
                            eq.receive(link, &frame)?
                        } else if frame.seq <= GESTURE_SEQ_MAX {
                            gestures.receive(link, &frame)?
                        } else if frame.seq <= MORE_SEQ_MAX {
                            more.receive(link, &frame)?
                        } else {
                            None
                        };
                        if let Some(event) = event
                            && events.blocking_send(event).is_err()
                        {
                            return Ok(());
                        }
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
