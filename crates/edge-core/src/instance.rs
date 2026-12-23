//! What the host keeps of one running instance (contracts C2 §3 and §4,
//! C1 §8): its limits, its handles, its timers, the events it has not read
//! yet, and how long it has computed without waiting. The firmware supplies
//! the clock, in microseconds since boot, and does the waiting.

use crate::Errno;
use crate::handles::{Handle, HandleTable};

/// The limits of an instance (C1 §8), as far as the host enforces them yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of linear memory.
    pub memory: u32,
    /// Bytes of WebAssembly stack.
    pub stack: u32,
    /// Open handles.
    pub handles: u32,
    /// Milliseconds an instance may compute without a call that waits.
    pub run_slice_ms: u32,
}

impl Limits {
    /// The defaults of an `untrusted` container.
    pub const UNTRUSTED: Limits = Limits {
        memory: 16_384,
        stack: 8_192,
        handles: 16,
        run_slice_ms: 2_000,
    };
}

/// Bytes of an event record as `poll` writes it.
pub const EVENT_BYTES: usize = 16;
/// Event kind `MESSAGE`: a message is at the head of the mailbox.
pub const MESSAGE: u16 = 1;
/// Event kind `TIMER`: a timer fired.
pub const TIMER: u16 = 5;
/// Event kind `PIN`: a watched pin changed.
pub const PIN: u16 = 6;
/// Event kind `STOP`: the instance is asked to end.
pub const STOP: u16 = 7;

/// Calls outside its grants that an instance may make in a minute; one
/// more is a violation (C2 §5.2).
pub const DENIED_A_MINUTE: u32 = 100;

/// Milliseconds a stop waits for a `poll` to report it before
/// `edge_on_stop` is called in its place (C2 §4.4).
pub const ON_STOP_AFTER_MS: u32 = 100;

/// Why an instance is asked to stop (C4 §5.2), as the `STOP` event says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// A person asked.
    Operator = 1,
    /// The runlevel dropped below the container's.
    Runlevel = 2,
    /// A new version takes its place.
    Update = 3,
    /// The container is uninstalled.
    Uninstall = 4,
    /// The goal disables it.
    Goal = 5,
    /// The device goes to sleep.
    Sleep = 6,
}

/// One event of `poll` (C2 §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// What happened: [`MESSAGE`], [`TIMER`], [`PIN`] or [`STOP`].
    pub kind: u16,
    /// The handle it happened to, or 0.
    pub handle: Handle,
    /// First value, by kind.
    pub a: u32,
    /// Second value, by kind.
    pub b: u32,
}

impl Event {
    /// The record as a guest reads it: little-endian, flags zero.
    pub fn encode(&self) -> [u8; EVENT_BYTES] {
        let mut record = [0; EVENT_BYTES];
        record[..2].copy_from_slice(&self.kind.to_le_bytes());
        record[4..8].copy_from_slice(&self.handle.to_le_bytes());
        record[8..12].copy_from_slice(&self.a.to_le_bytes());
        record[12..].copy_from_slice(&self.b.to_le_bytes());
        record
    }
}

/// A timer of `edge:time@1.timer`.
#[derive(Debug)]
struct Timer {
    /// When it fires next, if it still does.
    due: Option<u64>,
    /// Microseconds between two firings; 0 for a timer that fires once.
    period: u64,
    /// Times it fired since that was last reported.
    fired: u32,
}

/// A pin of `edge:gpio@1.open`.
#[derive(Debug)]
struct Pin {
    pin: u8,
    /// The edges that are watched: bit 0 rising, bit 1 falling.
    edges: u8,
    /// The level after a watched edge that was not reported yet.
    changed: Option<bool>,
    /// The level it was last known to have: an edge is a change of it.
    /// A chip may tell of one edge twice, or of one as its interrupt is
    /// enabled, and neither is an edge.
    level: bool,
}

/// What a handle names.
#[derive(Debug)]
enum Resource {
    Timer(Timer),
    /// The container's key-value store of `edge:kv@1.open`.
    Kv,
    Pin(Pin),
}

/// What a closed handle named, as far as the firmware holds something for
/// it that it now gives back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// A timer.
    Timer,
    /// A key-value store.
    Kv,
    /// This pin.
    Pin(u8),
}

impl Resource {
    fn closed(&self) -> Closed {
        match self {
            Resource::Timer(_) => Closed::Timer,
            Resource::Kv => Closed::Kv,
            Resource::Pin(pin) => Closed::Pin(pin.pin),
        }
    }
}

/// The record of one running instance.
#[derive(Debug)]
pub struct Instance {
    limits: Limits,
    handles: HandleTable<Resource>,
    /// The minute in which it was last refused a call outside its grants,
    /// and how many such calls it made in it.
    denied: (u64, u32),
    /// A stop that was asked for and not yet reported: grace, reason, and
    /// when it was asked.
    stop: Option<(u32, StopReason, u64)>,
    /// Whether the instance ever called `poll`: whether an event reaches it.
    polls: bool,
    /// Whether its module exports `edge_on_stop` (C2 §4.4).
    on_stop: bool,
    /// Since when it computes, unless it is in a call that waits.
    computing: Option<u64>,
}

fn micros(ms: i32) -> Result<u64, Errno> {
    u64::try_from(ms)
        .map(|ms| ms * 1000)
        .map_err(|_| Errno::InvalidArgument)
}

impl Instance {
    /// The record of an instance that starts to compute at `now`.
    pub fn new(limits: Limits, now: u64) -> Instance {
        Instance {
            limits,
            handles: HandleTable::new(limits.handles as usize),
            denied: (0, 0),
            stop: None,
            polls: false,
            on_stop: false,
            computing: Some(now),
        }
    }

    /// The same record, of an instance whose module exports `edge_on_stop`.
    pub fn with_on_stop(mut self) -> Instance {
        self.on_stop = true;
        self
    }

    /// The limits it runs under.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Open handles.
    pub fn handles(&self) -> usize {
        self.handles.len()
    }

    /// `edge:time@1.timer`: a timer that fires after `delay_ms`, then every
    /// `period_ms` if that is not 0.
    pub fn timer(&mut self, now: u64, delay_ms: i32, period_ms: i32) -> Result<Handle, Errno> {
        let timer = Timer {
            due: Some(now + micros(delay_ms)?),
            period: micros(period_ms)?,
            fired: 0,
        };
        self.handles.open(Resource::Timer(timer))
    }

    /// `edge:kv@1.open`: a handle to the container's key-value store.
    pub fn open_kv(&mut self) -> Result<Handle, Errno> {
        self.handles.open(Resource::Kv)
    }

    /// Whether `handle` is one of [`Instance::open_kv`].
    pub fn kv(&mut self, handle: Handle) -> Result<(), Errno> {
        match self.handles.get_mut(handle)? {
            Resource::Kv => Ok(()),
            _ => Err(Errno::InvalidArgument),
        }
    }

    /// `edge:gpio@1.open`: a handle to `pin`, which the firmware holds for
    /// this instance.
    pub fn open_pin(&mut self, pin: u8) -> Result<Handle, Errno> {
        self.handles.open(Resource::Pin(Pin {
            pin,
            edges: 0,
            changed: None,
            level: false,
        }))
    }

    fn pin_mut(&mut self, handle: Handle) -> Result<&mut Pin, Errno> {
        match self.handles.get_mut(handle)? {
            Resource::Pin(pin) => Ok(pin),
            _ => Err(Errno::InvalidArgument),
        }
    }

    /// The pin `handle` names.
    pub fn pin(&mut self, handle: Handle) -> Result<u8, Errno> {
        self.pin_mut(handle).map(|pin| pin.pin)
    }

    /// `edge:gpio@1.watch`: from now on the edges of the bits of `edges`
    /// (1 rising, 2 falling) are `PIN` events; 0 ends the watch. `level`
    /// is the pin's now. Gives the pin.
    pub fn watch(&mut self, handle: Handle, edges: u32, level: bool) -> Result<u8, Errno> {
        let pin = self.pin_mut(handle)?;
        if edges > 3 {
            return Err(Errno::InvalidArgument);
        }
        pin.edges = edges as u8;
        pin.level = level;
        if edges == 0 {
            pin.changed = None;
        }
        Ok(pin.pin)
    }

    /// `pin` went to `level`. Says whether that is an event for this
    /// instance: it watches that edge of the pin.
    pub fn pin_changed(&mut self, pin: u8, level: bool) -> bool {
        let edge = if level { 1 } else { 2 };
        let held = self
            .handles
            .iter_mut()
            .find_map(|(_, resource)| match resource {
                Resource::Pin(held) if held.pin == pin => Some(held),
                _ => None,
            });
        let Some(held) = held else {
            return false;
        };
        let told = held.level != level && held.edges & edge != 0;
        held.level = level;
        if told {
            held.changed = Some(level);
        }
        told
    }

    /// A call outside the instance's grants was refused at `now`. Says
    /// whether that was one too many (C2 §5.2): more than
    /// [`DENIED_A_MINUTE`] in a minute.
    pub fn denied(&mut self, now: u64) -> bool {
        let minute = now / 60_000_000;
        let (last, count) = self.denied;
        self.denied = (minute, if minute == last { count + 1 } else { 1 });
        self.denied.1 > DENIED_A_MINUTE
    }

    /// `edge:core@1.close`: what the handle named.
    pub fn close(&mut self, handle: Handle) -> Result<Closed, Errno> {
        self.handles.close(handle).map(|resource| resource.closed())
    }

    /// Whether a stop was asked for that no `poll` has said yet.
    pub fn stop_unsaid(&self) -> bool {
        self.stop.is_some()
    }

    /// The events pending at `now`, at most `max` of them: a stop first,
    /// then the timers that fired and the pins that changed. What is given
    /// here is not given again.
    pub fn poll(&mut self, now: u64, max: usize) -> Vec<Event> {
        self.polls = true;
        let mut events = Vec::new();
        if max > 0
            && let Some((grace, reason, _)) = self.stop.take()
        {
            events.push(Event {
                kind: STOP,
                handle: 0,
                a: grace,
                b: reason as u32,
            });
        }
        for (handle, resource) in self.handles.iter_mut() {
            match resource {
                Resource::Timer(timer) => {
                    if let Some(due) = timer.due.filter(|&due| due <= now) {
                        // Every firing that was missed counts, and the next
                        // one keeps the timer's beat.
                        let missed = (now - due).checked_div(timer.period).unwrap_or(0);
                        timer.fired = timer
                            .fired
                            .saturating_add(u32::try_from(missed + 1).unwrap_or(u32::MAX));
                        timer.due = (timer.period > 0).then(|| due + (missed + 1) * timer.period);
                    }
                    if timer.fired > 0 && events.len() < max {
                        events.push(Event {
                            kind: TIMER,
                            handle,
                            a: core::mem::take(&mut timer.fired),
                            b: 0,
                        });
                    }
                }
                Resource::Pin(pin) => {
                    if events.len() < max
                        && let Some(level) = pin.changed.take()
                    {
                        events.push(Event {
                            kind: PIN,
                            handle,
                            a: u32::from(level),
                            b: 0,
                        });
                    }
                }
                Resource::Kv => {}
            }
        }
        events
    }

    /// Whether an event is pending that a `poll` with room for it would
    /// give: one it had no room for stays pending.
    pub fn pending(&self) -> bool {
        self.stop.is_some()
            || self.handles.resources().any(|resource| match resource {
                Resource::Timer(timer) => timer.fired > 0,
                Resource::Pin(pin) => pin.changed.is_some(),
                Resource::Kv => false,
            })
    }

    /// When the next timer fires, if one is set: until then a `poll` that
    /// found nothing has nothing to find.
    pub fn next_due(&mut self) -> Option<u64> {
        self.handles
            .iter_mut()
            .filter_map(|(_, resource)| match resource {
                Resource::Timer(timer) => timer.due,
                _ => None,
            })
            .min()
    }

    /// Asks the instance at `now` to stop within `grace_ms`. Says whether
    /// it can hear of it: one that never called `poll` reads no event, and
    /// unless its module exports `edge_on_stop` it can only be killed.
    pub fn ask_stop(&mut self, now: u64, grace_ms: u32, reason: StopReason) -> bool {
        let hears = self.polls || self.on_stop;
        if hears {
            self.stop = Some((grace_ms, reason, now));
        }
        hears
    }

    /// Whether `edge_on_stop` is to be called at `now`, as a host call of
    /// the instance returns: its module exports it, and a stop was asked
    /// for [`ON_STOP_AFTER_MS`] ago or longer that no `poll` has reported.
    /// The call takes the place of the event: it is due once for a stop.
    pub fn on_stop_due(&mut self, now: u64) -> bool {
        let due = self.on_stop
            && self
                .stop
                .is_some_and(|(_, _, asked)| now >= asked + u64::from(ON_STOP_AFTER_MS) * 1000);
        if due {
            self.stop = None;
        }
        due
    }

    /// The instance enters a call that waits: it no longer computes.
    pub fn wait_begins(&mut self) {
        self.computing = None;
    }

    /// The call that waits returns at `now`: the instance computes again.
    pub fn wait_ends(&mut self, now: u64) {
        self.computing = Some(now);
    }

    /// Whether the instance has computed for longer than its `run_slice`
    /// without waiting (C4 §5.4).
    pub fn over_slice(&self, now: u64) -> bool {
        self.computing.is_some_and(|since| {
            now.saturating_sub(since) > u64::from(self.limits.run_slice_ms) * 1000
        })
    }

    /// The instance has ended: closes every handle it held (C2 §3), and
    /// says what they named, the one opened last first.
    pub fn end(&mut self) -> Vec<Closed> {
        self.computing = None;
        let closed = self.handles.close_all();
        closed.iter().map(Resource::closed).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1000;

    fn instance() -> Instance {
        Instance::new(Limits::UNTRUSTED, 0)
    }

    #[test]
    fn an_event_record_is_sixteen_bytes_little_endian() {
        let event = Event {
            kind: TIMER,
            handle: 0x1002,
            a: 3,
            b: 0x0a0b_0c0d,
        };
        assert_eq!(
            event.encode(),
            [
                5, 0, 0, 0, 2, 0x10, 0, 0, 3, 0, 0, 0, 0x0d, 0x0c, 0x0b, 0x0a
            ]
        );
    }

    #[test]
    fn a_timer_fires_once_after_its_delay() {
        let mut instance = instance();
        let h = instance.timer(0, 50, 0).expect("a timer");
        assert_eq!(instance.next_due(), Some(50 * MS));
        assert_eq!(instance.poll(49 * MS, 8), []);
        let fired = instance.poll(50 * MS, 8);
        assert_eq!(
            fired,
            [Event {
                kind: TIMER,
                handle: h,
                a: 1,
                b: 0
            }]
        );
        // Reported once, and it does not fire again.
        assert_eq!(instance.poll(500 * MS, 8), []);
        assert_eq!(instance.next_due(), None);
        // It stays a handle until it is closed.
        assert_eq!(instance.handles(), 1);
        assert_eq!(instance.close(h), Ok(Closed::Timer));
        assert_eq!(instance.close(h), Err(Errno::NoSuchResource));
    }

    #[test]
    fn a_periodic_timer_counts_what_was_missed_and_keeps_its_beat() {
        let mut instance = instance();
        let h = instance.timer(0, 10, 100).expect("a timer");
        assert_eq!(instance.poll(10 * MS, 8)[0].a, 1);
        assert_eq!(instance.next_due(), Some(110 * MS));
        // Read late: at 345 ms it has fired at 110, 210 and 310.
        let late = instance.poll(345 * MS, 8);
        assert_eq!((late[0].handle, late[0].a), (h, 3));
        assert_eq!(instance.next_due(), Some(410 * MS));
    }

    #[test]
    fn a_poll_gives_at_most_what_was_asked_and_keeps_the_rest() {
        let mut instance = instance();
        let a = instance.timer(0, 1, 0).expect("a timer");
        let b = instance.timer(0, 1, 0).expect("a timer");
        assert_eq!(instance.poll(5 * MS, 0), []);
        let first = instance.poll(5 * MS, 1);
        let second = instance.poll(5 * MS, 1);
        assert_eq!((first.len(), second.len()), (1, 1));
        let mut handles = [first[0].handle, second[0].handle];
        handles.sort_unstable();
        assert_eq!(handles, [a.min(b), a.max(b)]);
        assert_eq!(instance.poll(5 * MS, 1), []);
    }

    #[test]
    fn bad_times_and_one_handle_too_many_are_refused() {
        let mut instance = instance();
        assert_eq!(instance.timer(0, -1, 0), Err(Errno::InvalidArgument));
        assert_eq!(instance.timer(0, 0, -5), Err(Errno::InvalidArgument));
        for _ in 0..Limits::UNTRUSTED.handles {
            instance.timer(0, 1, 0).expect("within the limit");
        }
        assert_eq!(instance.timer(0, 1, 0), Err(Errno::QuotaExceeded));
    }

    #[test]
    fn an_event_without_room_stays_pending() {
        let mut instance = instance();
        let timer = instance.timer(0, 10, 0).expect("a timer");
        assert!(!instance.pending());
        assert!(instance.poll(20 * MS, 0).is_empty());
        assert!(instance.pending(), "fired, and not given");
        assert_eq!(instance.next_due(), None, "nothing more to wait for");
        assert_eq!(
            instance.poll(30 * MS, 4),
            [Event {
                kind: TIMER,
                handle: timer,
                a: 1,
                b: 0
            }]
        );
        assert!(!instance.pending());
    }

    #[test]
    fn on_stop_is_called_once_when_no_poll_took_the_stop() {
        let mut instance = Instance::new(Limits::UNTRUSTED, 0).with_on_stop();
        assert!(!instance.on_stop_due(500 * MS), "no stop was asked for");
        // Heard without ever having polled.
        assert!(instance.ask_stop(10 * MS, 2000, StopReason::Operator));
        assert!(!instance.on_stop_due(109 * MS), "a poll may still come");
        assert!(instance.on_stop_due(110 * MS));
        assert!(!instance.on_stop_due(111 * MS), "once for a stop");
        assert!(instance.poll(112 * MS, 8).is_empty(), "and no event after");

        // A poll in time gets the event, and then there is no call.
        assert!(instance.ask_stop(200 * MS, 2000, StopReason::Update));
        assert_eq!(instance.poll(250 * MS, 8).len(), 1);
        assert!(!instance.on_stop_due(400 * MS));
    }

    #[test]
    fn a_stop_is_the_first_event_and_comes_once() {
        let mut instance = instance();
        instance.timer(0, 1, 0).expect("a timer");
        // An instance that has never polled reads no event.
        assert!(!instance.ask_stop(0, 2000, StopReason::Operator));
        assert_eq!(instance.poll(5 * MS, 8).len(), 1);
        assert!(instance.ask_stop(5 * MS, 2000, StopReason::Update));
        // Without `edge_on_stop` there is nothing to call, however late.
        assert!(!instance.on_stop_due(500 * MS));
        assert_eq!(
            instance.poll(6 * MS, 8),
            [Event {
                kind: STOP,
                handle: 0,
                a: 2000,
                b: 3
            }]
        );
        assert_eq!(instance.poll(7 * MS, 8), []);
    }

    #[test]
    fn only_computing_counts_against_the_slice() {
        let mut instance = instance();
        assert!(!instance.over_slice(2000 * MS));
        assert!(instance.over_slice(2000 * MS + 1));
        // An hour in a call that waits is not computing.
        instance.wait_begins();
        assert!(!instance.over_slice(3_600_000 * MS));
        instance.wait_ends(3_600_000 * MS);
        assert!(!instance.over_slice(3_602_000 * MS));
        assert!(instance.over_slice(3_602_001 * MS));
    }

    #[test]
    fn the_end_closes_every_handle() {
        let mut instance = instance();
        let h = instance.timer(0, 1, 1).expect("a timer");
        instance.timer(0, 1, 0).expect("a timer");
        assert_eq!(instance.end(), [Closed::Timer, Closed::Timer]);
        assert_eq!(instance.handles(), 0);
        assert_eq!(instance.close(h), Err(Errno::NoSuchResource));
        assert_eq!(instance.next_due(), None);
        assert!(!instance.over_slice(u64::MAX));
    }

    #[test]
    fn a_watched_pin_gives_one_event_for_the_edges_between_two_polls() {
        let mut instance = instance();
        let h = instance.open_pin(4).expect("a pin");
        assert_eq!(instance.pin(h), Ok(4));
        // Not watched: no event.
        assert!(!instance.pin_changed(4, true));
        assert_eq!(instance.watch(h, 4, false), Err(Errno::InvalidArgument));
        assert_eq!(instance.watch(h, 3, false), Ok(4));
        assert!(instance.pin_changed(4, true));
        assert!(!instance.pin_changed(4, true), "told twice");
        assert!(instance.pin_changed(4, false));
        assert!(!instance.pin_changed(5, true), "another pin");
        assert!(instance.pending());
        let event = Event {
            kind: PIN,
            handle: h,
            a: 0,
            b: 0,
        };
        assert_eq!(instance.poll(0, 8), [event]);
        assert_eq!(instance.poll(0, 8), []);
        // Rising edges only.
        assert_eq!(instance.watch(h, 1, false), Ok(4));
        assert!(!instance.pin_changed(4, false));
        assert!(instance.pin_changed(4, true));
        assert_eq!(instance.poll(0, 8), [Event { a: 1, ..event }]);
        // What is told to the level the pin had when the watch began is
        // no edge.
        assert_eq!(instance.watch(h, 3, true), Ok(4));
        assert!(!instance.pin_changed(4, true));
        assert!(instance.pin_changed(4, false));
        assert_eq!(instance.poll(0, 8), [event]);
        // A fall that is not watched is still the level a rise is from.
        assert_eq!(instance.watch(h, 1, true), Ok(4));
        assert!(!instance.pin_changed(4, false));
        assert!(instance.pin_changed(4, true));
        assert_eq!(instance.poll(0, 8), [Event { a: 1, ..event }]);
        assert_eq!(instance.watch(h, 1, false), Ok(4));
        // An edge that no poll had room for stays; the end of the watch
        // takes it away.
        assert!(instance.pin_changed(4, true));
        assert_eq!(instance.poll(0, 0), []);
        assert_eq!(instance.watch(h, 0, true), Ok(4));
        assert!(!instance.pending());
    }

    #[test]
    fn a_handle_is_of_one_kind() {
        let mut instance = instance();
        let timer = instance.timer(0, 10, 0).expect("a timer");
        let kv = instance.open_kv().expect("a store");
        let pin = instance.open_pin(2).expect("a pin");
        assert_eq!(instance.kv(kv), Ok(()));
        assert_eq!(instance.kv(pin), Err(Errno::InvalidArgument));
        assert_eq!(instance.pin(timer), Err(Errno::InvalidArgument));
        assert_eq!(instance.pin(0x7fff_ffff), Err(Errno::NoSuchResource));
        assert_eq!(instance.close(pin), Ok(Closed::Pin(2)));
        assert_eq!(instance.pin(pin), Err(Errno::NoSuchResource));
        let again = instance.open_pin(3).expect("a pin");
        // The end closes what was opened last first.
        assert_eq!(instance.end(), [Closed::Pin(3), Closed::Kv, Closed::Timer]);
        assert_eq!(instance.pin(again), Err(Errno::NoSuchResource));
    }

    #[test]
    fn more_than_a_hundred_refused_calls_in_a_minute_are_a_violation() {
        const MINUTE: u64 = 60_000_000;
        let mut instance = instance();
        for _ in 0..DENIED_A_MINUTE {
            assert!(!instance.denied(MINUTE + 5));
        }
        assert!(instance.denied(2 * MINUTE - 1));
        // A new minute counts from one.
        assert!(!instance.denied(2 * MINUTE));
    }
}
