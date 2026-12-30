//! The locator rings both buds. A fresh full position reply is required even
//! after a successful read-only check. Never repeat the start packet.
use super::{Event, FindStatus, Link, Placement, mpsc, sync};
use buds_protocol::{
    EarPosition, FindTarget, Frame, find_ack, find_request, find_target, request, update_placement,
};
use std::{
    io,
    time::{Duration, Instant},
};

const REPLY: Duration = Duration::from_millis(750);
const PERIOD: Duration = Duration::from_millis(450);

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Check,
    Start(FindTarget),
    Stop,
}

#[derive(Clone, Copy)]
enum Step {
    Idle,
    Check {
        target: Option<FindTarget>,
        until: Instant,
    },
    Armed {
        target: FindTarget,
        until: Instant,
    },
    Start {
        until: Instant,
    },
    Ring {
        poll: Instant,
    },
    Monitor {
        until: Instant,
    },
    Stop {
        until: Instant,
        retry: bool,
    },
    Unconfirmed,
}

pub(super) struct Controller {
    actions: sync::Receiver<(u64, Action)>,
    id: u64,
    seq: u8,
    step: Step,
    notice: Option<FindStatus>,
}

impl Controller {
    pub fn new(actions: sync::Receiver<(u64, Action)>) -> Self {
        Self {
            actions,
            id: 0,
            seq: 0,
            step: Step::Idle,
            notice: None,
        }
    }

    fn next_seq(&mut self) -> u8 {
        self.seq = match self.seq {
            0 | 0xff => 0xf3,
            seq => seq + 1,
        };
        self.seq
    }

    fn query(&mut self, link: &mut dyn Link) -> io::Result<()> {
        link.write_all(&request(0x0109, self.next_seq(), &[]))?;
        link.flush()
    }

    fn write(&mut self, link: &mut dyn Link, play: bool) -> io::Result<()> {
        // Both writes get the same 8400 reply, with no echo of the on/off
        // byte. Keep the sequence parity disjoint even after monitor wraps.
        while self.next_seq() & 1 != u8::from(play) {}
        link.write_all(&find_request(self.seq, play))?;
        link.flush()
    }

    fn finish(&mut self, status: FindStatus) {
        self.step = if status == FindStatus::Unconfirmed {
            Step::Unconfirmed
        } else {
            Step::Idle
        };
        self.notice = Some(status);
    }

    fn stop(&mut self, link: &mut dyn Link, retry: bool) -> io::Result<()> {
        self.step = Step::Stop {
            until: Instant::now() + REPLY,
            retry,
        };
        self.notice = Some(FindStatus::Stopping);
        self.write(link, false)
    }

    pub fn shutdown(&mut self, link: &mut dyn Link) {
        if !matches!(
            self.step,
            Step::Idle | Step::Check { .. } | Step::Armed { .. }
        ) {
            let _ = self.write(link, false);
        }
    }

    pub fn unsafe_position(&mut self, link: &mut dyn Link) -> io::Result<()> {
        match self.step {
            Step::Check { .. } | Step::Armed { .. } => self.finish(FindStatus::Blocked),
            Step::Start { .. } | Step::Ring { .. } | Step::Monitor { .. } => {
                self.stop(link, true)?
            }
            _ => {}
        }
        Ok(())
    }

    pub fn tick(
        &mut self,
        link: &mut dyn Link,
        placement: Placement,
        events: &mpsc::Sender<Event>,
    ) -> io::Result<Option<Event>> {
        // Dedicated lane: a Stop arriving while read() was blocked cancels a
        // queued start or a freshly armed request before we write anything.
        if let Some((id, action)) = self.actions.try_iter().last() {
            self.id = id;
            match action {
                Action::Stop => match self.step {
                    Step::Idle | Step::Check { .. } | Step::Armed { .. } => {
                        if self.notice != Some(FindStatus::Stopped) {
                            self.finish(FindStatus::Idle);
                        }
                    }
                    Step::Stop { .. } => {}
                    _ => self.stop(link, true)?,
                },
                Action::Start(target) if find_target(placement) != Some(target) => {
                    self.finish(FindStatus::Blocked)
                }
                Action::Start(_) | Action::Check => {
                    self.step = Step::Check {
                        target: match action {
                            Action::Start(target) => Some(target),
                            _ => None,
                        },
                        until: Instant::now() + REPLY,
                    };
                    self.query(link)?;
                }
            }
        }

        let now = Instant::now();
        match self.step {
            Step::Check { until, .. } if now >= until => self.finish(FindStatus::Failed),
            Step::Armed { target, until } => {
                if now >= until || find_target(placement) != Some(target) || events.is_closed() {
                    self.finish(FindStatus::Blocked);
                } else {
                    // Arm the exit guard before even attempting to write.
                    self.step = Step::Start { until: now + REPLY };
                    self.write(link, true)?;
                }
            }
            Step::Start { until } | Step::Monitor { until } if now >= until => {
                self.stop(link, true)?
            }
            Step::Ring { poll } if now >= poll => {
                self.step = Step::Monitor { until: now + REPLY };
                self.query(link)?;
            }
            Step::Stop { until, retry } if now >= until => {
                if retry {
                    self.stop(link, false)?;
                } else {
                    self.finish(FindStatus::Unconfirmed);
                }
            }
            _ => {}
        }
        Ok(self
            .notice
            .take()
            .map(|status| Event::Find(self.id, status)))
    }

    pub fn receive(
        &mut self,
        link: &mut dyn Link,
        previous: Placement,
        frame: &Frame,
    ) -> io::Result<()> {
        let now = Instant::now();
        if frame.cmd == 0x8400 && frame.seq == self.seq {
            match self.step {
                Step::Start { until } if now < until && find_ack(frame) => {
                    self.step = Step::Ring {
                        poll: until - REPLY + PERIOD,
                    };
                    self.notice = Some(FindStatus::Ringing);
                }
                Step::Start { .. } => self.stop(link, true)?,
                Step::Stop { until, .. } if now < until && find_ack(frame) => {
                    self.finish(FindStatus::Stopped)
                }
                _ => {}
            }
            return Ok(());
        }
        let direct = frame.cmd == 0x8109;
        if !direct && !(frame.cmd == 0x0204 && frame.payload.first() == Some(&2)) {
            return Ok(());
        }
        // Events can invalidate a pending start, but only a status-00 full
        // reply on this controller's sequence can authorize one.
        if direct && frame.payload.first() != Some(&0) {
            return self.unsafe_position(link);
        }
        let Some(position) = update_placement(previous, frame) else {
            return self.unsafe_position(link);
        };
        let Some(current) = find_target(position) else {
            return self.unsafe_position(link);
        };
        match self.step {
            Step::Check {
                target: Some(target),
                ..
            }
            | Step::Armed { target, .. }
                if current != target =>
            {
                return self.unsafe_position(link);
            }
            Step::Start { .. } | Step::Ring { .. } | Step::Monitor { .. } => {
                // Only the continuously covered sensors from the confirmed
                // start may stay covered. Clearing one revokes its exception,
                // including between consecutive frames of the same read.
                let newly_worn =
                    |before, after| before != after && after == Some(EarPosition::InEar);
                if newly_worn(previous.left, position.left)
                    || newly_worn(previous.right, position.right)
                {
                    return self.unsafe_position(link);
                }
            }
            _ => {}
        }
        if direct && frame.seq == self.seq {
            match self.step {
                Step::Check { target, until } if now < until => {
                    if let Some(target) = target {
                        // Defer the actual start until every frame from this
                        // same read has been checked for a wear notification.
                        self.step = Step::Armed { target, until };
                    } else {
                        self.finish(FindStatus::Idle);
                    }
                }
                Step::Monitor { until } if now < until => {
                    self.step = Step::Ring { poll: now + PERIOD };
                }
                _ => {}
            }
        }
        Ok(())
    }
}
