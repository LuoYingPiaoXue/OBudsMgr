//! Bindings are written as a whole table. Re-read it just before the write,
//! and verify both the resulting table and any known cycle after the write.
use super::{
    EQ_SEQ_MAX, Event, FREE4_DYNAUDIO, FREE4_STANDARD, GESTURE_SEQ_MAX, GestureChange,
    GestureStatus, Link,
};
use buds_protocol::{
    Frame, GestureMap, gesture_map, gesture_request, gesture_set_request, hold_cycle,
    hold_cycle_request, product_id, product_request,
};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Check {
    Read,
    Conflict,
    Verify(GestureMap),
}

impl Check {
    fn result(self, actual: GestureMap) -> GestureStatus {
        match self {
            Self::Conflict => GestureStatus::Mismatch(actual),
            Self::Verify(target) if target.cycle.is_some() && actual.cycle.is_none() => {
                GestureStatus::Unconfirmed
            }
            Self::Verify(target) if actual != target => GestureStatus::Mismatch(actual),
            _ => GestureStatus::Ready(actual),
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    Identify,
    Prepare(GestureChange),
    Ack(u16, GestureMap),
    Settle(GestureMap),
    Table(Check),
    Cycle(Check, GestureMap),
}

#[derive(Default)]
pub(super) struct Controller {
    identified: bool,
    confirmed: Option<GestureMap>,
    seq: u8,
    pending: Option<(Step, Instant)>,
}

impl Controller {
    pub(super) fn identifying(&self, seq: u8) -> bool {
        self.seq == seq
            && matches!(self.pending, Some((Step::Identify, end)) if Instant::now() < end)
    }

    fn finish(&mut self, status: GestureStatus) -> Event {
        self.pending = None;
        self.confirmed = status.confirmed();
        Event::Gestures(status)
    }

    fn next_seq(&mut self) -> u8 {
        self.seq = match self.seq {
            0 | GESTURE_SEQ_MAX => EQ_SEQ_MAX + 1,
            seq => seq + 1,
        };
        self.seq
    }

    fn read(
        &mut self,
        link: &mut dyn Link,
        step: Step,
        request: fn(u8) -> Vec<u8>,
    ) -> io::Result<Option<Event>> {
        link.write_all(&request(self.next_seq()))?;
        link.flush()?;
        self.pending = Some((step, Instant::now() + Duration::from_millis(1500)));
        Ok(None)
    }

    pub(super) fn start(
        &mut self,
        link: &mut dyn Link,
        change: Option<GestureChange>,
    ) -> io::Result<Option<Event>> {
        if self.pending.is_some() {
            return Ok(None);
        }
        let Some(change) = change else {
            return if self.identified {
                self.read(link, Step::Table(Check::Read), gesture_request)
            } else {
                self.read(link, Step::Identify, product_request)
            };
        };
        if !self.identified || self.confirmed.and_then(|map| change.apply(map)).is_none() {
            return Ok(Some(self.finish(GestureStatus::Failed)));
        }
        match change {
            GestureChange::Binding { .. } => {
                self.read(link, Step::Prepare(change), gesture_request)
            }
            GestureChange::Cycle(_) => self.read(link, Step::Prepare(change), hold_cycle_request),
        }
    }

    fn write(
        &mut self,
        link: &mut dyn Link,
        change: GestureChange,
        fresh: Option<&Frame>,
    ) -> io::Result<Option<Event>> {
        let Some(current) = self.confirmed.take() else {
            return Ok(Some(self.finish(GestureStatus::Failed)));
        };
        let Some(target) = change.apply(current) else {
            return Ok(Some(self.finish(GestureStatus::Failed)));
        };
        let Some(bytes) = gesture_set_request(self.next_seq(), change, current, fresh) else {
            return Ok(Some(self.finish(GestureStatus::Failed)));
        };
        let ack = match change {
            GestureChange::Binding { .. } => 0x8401,
            GestureChange::Cycle(_) => 0x8404,
        };
        link.write_all(&bytes)?;
        link.flush()?;
        self.pending = Some((
            Step::Ack(ack, target),
            Instant::now() + Duration::from_millis(700),
        ));
        Ok(None)
    }

    fn table(
        &mut self,
        link: &mut dyn Link,
        check: Check,
        map: GestureMap,
    ) -> io::Result<Option<Event>> {
        if map.normal.iter().any(|ear| ear.contains(&Some(8)))
            || matches!(check, Check::Verify(target) if target.cycle.is_some())
        {
            return self.read(link, Step::Cycle(check, map), hold_cycle_request);
        }
        Ok(Some(self.finish(check.result(map))))
    }

    pub(super) fn expire(&mut self, link: &mut dyn Link) -> io::Result<Option<Event>> {
        let Some((step, deadline)) = self.pending else {
            return Ok(None);
        };
        if Instant::now() < deadline {
            return Ok(None);
        }
        let status = match step {
            Step::Ack(_, target) | Step::Settle(target) => {
                return self.read(link, Step::Table(Check::Verify(target)), gesture_request);
            }
            Step::Cycle(check, map) => check.result(map),
            Step::Table(Check::Verify(_)) => GestureStatus::Unconfirmed,
            _ => GestureStatus::Failed,
        };
        Ok(Some(self.finish(status)))
    }

    pub(super) fn receive(
        &mut self,
        link: &mut dyn Link,
        frame: &Frame,
    ) -> io::Result<Option<Event>> {
        let Some((step, deadline)) = self.pending else {
            return Ok(None);
        };
        if frame.seq != self.seq {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return self.expire(link);
        }
        let status = match (step, frame.cmd) {
            (Step::Identify, 0x8103) => match product_id(frame) {
                Some(FREE4_DYNAUDIO | FREE4_STANDARD) => {
                    self.identified = true;
                    return self.read(link, Step::Table(Check::Read), gesture_request);
                }
                Some(_) => GestureStatus::Unsupported,
                None => GestureStatus::Failed,
            },
            (Step::Prepare(change @ GestureChange::Cycle(_)), 0x810c) => {
                match (self.confirmed, hold_cycle(frame)) {
                    (Some(current), Some(mask)) if current.cycle == Some(mask) => {
                        return self.write(link, change, None);
                    }
                    (Some(_), Some(_)) => {
                        return self.read(link, Step::Table(Check::Conflict), gesture_request);
                    }
                    _ => GestureStatus::Failed,
                }
            }
            (Step::Prepare(change @ GestureChange::Binding { .. }), 0x8108) => {
                match gesture_map(frame) {
                    Some(fresh)
                        if self.confirmed.is_some_and(|old| {
                            fresh.normal == old.normal && fresh.calls == old.calls
                        }) =>
                    {
                        return self.write(link, change, Some(frame));
                    }
                    Some(fresh) => return self.table(link, Check::Conflict, fresh),
                    None => GestureStatus::Failed,
                }
            }
            (Step::Ack(ack, target), cmd) if ack == cmd => {
                // Some devices acknowledge before the new bindings are readable.
                // Keep serving reads and other controllers during this interval.
                self.pending = Some((
                    Step::Settle(target),
                    Instant::now() + Duration::from_millis(450),
                ));
                return Ok(None);
            }
            (Step::Table(check), 0x8108) => match gesture_map(frame) {
                Some(map) => return self.table(link, check, map),
                None if matches!(check, Check::Verify(_)) => GestureStatus::Unconfirmed,
                None => GestureStatus::Failed,
            },
            (Step::Cycle(check, mut map), 0x810c) => {
                map.cycle = hold_cycle(frame);
                check.result(map)
            }
            _ => return Ok(None),
        };
        Ok(Some(self.finish(status)))
    }
}
