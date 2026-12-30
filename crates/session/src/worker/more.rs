//! Per-connection settings. A read can succeed partially, and writing one
//! setting must not hold up battery reads or any of the other controllers.
use super::{
    Event, FREE4_DYNAUDIO, FREE4_STANDARD, GESTURE_SEQ_MAX, Link, MORE_SEQ_MAX, MoreChange,
    MoreSettings, MoreStatus,
};
use buds_protocol::{Feature, Frame, MoreQuery, more_push, product_id, product_request};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Step {
    Identify,
    Read(MoreQuery),
    Prepare(MoreChange),
    Ack(MoreChange),
    Settle(MoreChange),
    Verify(MoreChange),
    Devices(MoreStatus),
}

#[derive(Default)]
pub(super) struct Controller {
    identified: bool,
    loaded: bool,
    settings: MoreSettings,
    seq: u8,
    pending: Option<(Step, u16, Instant)>,
}

impl Controller {
    pub(super) fn identifying(&self, seq: u8) -> bool {
        self.seq == seq
            && matches!(self.pending, Some((Step::Identify, _, end)) if Instant::now() < end)
    }

    fn finish(&mut self, status: MoreStatus) -> Event {
        self.pending = None;
        self.loaded = status.can_edit();
        Event::More(status, self.settings.clone())
    }

    fn send(&mut self, link: &mut dyn Link, step: Step) -> io::Result<Option<Event>> {
        self.seq = match self.seq {
            0 | MORE_SEQ_MAX => GESTURE_SEQ_MAX + 1,
            seq => seq + 1,
        };
        let (bytes, response) = match step {
            Step::Identify => (product_request(self.seq), 0x8103),
            Step::Ack(change) => (change.request(self.seq), change.ack()),
            Step::Read(query) => (query.request(self.seq), query.response()),
            Step::Devices(_) => (
                MoreQuery::Devices.request(self.seq),
                MoreQuery::Devices.response(),
            ),
            Step::Prepare(change) | Step::Verify(change) => {
                (change.query().request(self.seq), change.query().response())
            }
            Step::Settle(_) => unreachable!("settling never sends a frame"),
        };
        link.write_all(&bytes)?;
        link.flush()?;
        let timeout = if matches!(step, Step::Ack(_)) {
            700
        } else {
            1500
        };
        self.pending = Some((
            step,
            response,
            Instant::now() + Duration::from_millis(timeout),
        ));
        Ok(None)
    }

    pub(super) fn start(
        &mut self,
        link: &mut dyn Link,
        change: Option<MoreChange>,
    ) -> io::Result<Option<Event>> {
        if self.pending.is_some() {
            return Ok(None);
        }
        if let Some(change) = change {
            if !self.identified || !self.loaded {
                return Ok(Some(self.finish(MoreStatus::Failed)));
            }
            if !change.allowed(&self.settings) {
                return Ok(Some(self.finish(MoreStatus::Mismatch)));
            }
            return self.send(link, Step::Prepare(change));
        }
        self.settings = MoreSettings::default();
        self.loaded = false;
        let step = if self.identified {
            Step::Read(MoreQuery::Switches)
        } else {
            Step::Identify
        };
        self.send(link, step)
    }

    pub(super) fn push(&mut self, frame: &Frame) -> Option<Event> {
        if self.loaded && more_push(frame, &mut self.settings) && self.pending.is_none() {
            Some(Event::MorePush(self.settings.clone()))
        } else {
            None
        }
    }

    pub(super) fn expire(&mut self, link: &mut dyn Link) -> io::Result<Option<Event>> {
        match self.pending {
            Some((step, _, deadline)) if Instant::now() >= deadline => {
                self.advance(link, step, None)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn receive(
        &mut self,
        link: &mut dyn Link,
        frame: &Frame,
    ) -> io::Result<Option<Event>> {
        let Some((step, response, deadline)) = self.pending else {
            return Ok(None);
        };
        if self.seq != frame.seq || response != frame.cmd || matches!(step, Step::Settle(_)) {
            return Ok(None);
        }
        self.advance(link, step, (Instant::now() < deadline).then_some(frame))
    }

    // Treat missing fields and lost replies as unknown. Never show the
    // requested value just because the write was acknowledged.
    fn advance(
        &mut self,
        link: &mut dyn Link,
        step: Step,
        frame: Option<&Frame>,
    ) -> io::Result<Option<Event>> {
        let result = match step {
            Step::Identify => match frame.and_then(product_id) {
                Some(FREE4_DYNAUDIO | FREE4_STANDARD) => {
                    self.identified = true;
                    return self.send(link, Step::Read(MoreQuery::Switches));
                }
                Some(_) => MoreStatus::Unsupported,
                None => MoreStatus::Failed,
            },
            Step::Read(query) => {
                if let Some(frame) = frame {
                    query.parse(frame, &mut self.settings);
                }
                let next = match query {
                    MoreQuery::Switches => MoreQuery::Devices,
                    MoreQuery::Devices => MoreQuery::Volume,
                    MoreQuery::Volume => MoreQuery::Firmware,
                    MoreQuery::Firmware => {
                        let status = if self.settings == MoreSettings::default() {
                            MoreStatus::Failed
                        } else {
                            MoreStatus::Ready
                        };
                        return Ok(Some(self.finish(status)));
                    }
                };
                return self.send(link, Step::Read(next));
            }
            Step::Ack(change) => {
                // Some firmware reports the old game mode for about a second.
                // Even if the ACK was lost, only the read may follow.
                let delay = if matches!(change, MoreChange::Switch(Feature::Game, _)) {
                    1200
                } else {
                    450
                };
                self.pending = Some((
                    Step::Settle(change),
                    0,
                    Instant::now() + Duration::from_millis(delay),
                ));
                return Ok(None);
            }
            Step::Settle(change) => return self.send(link, Step::Verify(change)),
            Step::Prepare(change) | Step::Verify(change) => {
                let preparing = matches!(step, Step::Prepare(_));
                let before = self.settings.volume;
                let allowed = change.allowed(&self.settings);
                let valid = frame.is_some_and(|f| change.query().parse(f, &mut self.settings));
                let status = if !valid {
                    // Keep independent results such as firmware and device names.
                    match change {
                        MoreChange::Volume(_) => self.settings.volume = None,
                        MoreChange::Switch(Feature::Dual, _) => self.settings.dual = None,
                        MoreChange::Switch(Feature::Game, _) => self.settings.game = None,
                        MoreChange::Switch(Feature::SmartPause, _) => {
                            self.settings.smart_pause = None
                        }
                        MoreChange::Switch(Feature::Spatial, _) => self.settings.spatial = None,
                    }
                    if preparing {
                        MoreStatus::Failed
                    } else {
                        MoreStatus::Unconfirmed
                    }
                } else if preparing {
                    // For a switch, a changed old value would already be the
                    // requested value. Volume has ten possible values.
                    let same_volume =
                        !matches!(change, MoreChange::Volume(_)) || self.settings.volume == before;
                    if allowed && same_volume && change.allowed(&self.settings) {
                        return self.send(link, Step::Ack(change));
                    }
                    MoreStatus::Mismatch
                } else {
                    match change.matches(&self.settings) {
                        Some(true) => MoreStatus::Ready,
                        Some(false) => MoreStatus::Mismatch,
                        None => MoreStatus::Unconfirmed,
                    }
                };
                if matches!(change, MoreChange::Switch(Feature::Dual, _)) {
                    self.settings.devices = None;
                    return self.send(link, Step::Devices(status));
                }
                status
            }
            Step::Devices(status) => {
                if let Some(frame) = frame {
                    MoreQuery::Devices.parse(frame, &mut self.settings);
                }
                status
            }
        };
        Ok(Some(self.finish(result)))
    }
}
