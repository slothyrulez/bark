//! Whether this machine slept: one clock goes on while it sleeps, the other does not. On Linux these are
//! `CLOCK_BOOTTIME` and `CLOCK_MONOTONIC`. On a Mac `CLOCK_MONOTONIC` is the one that goes on, and
//! `CLOCK_UPTIME_RAW`, which `Instant` reads, stops.

use std::time::Duration;

use rustix::time::{ClockId, Timespec, clock_gettime};

/// Shorter sleeps are not worth new connections: the old ones are still alive after them.
pub const SLEPT: Duration = Duration::from_secs(5);

/// Told how far apart the two clocks are, now and then.
#[derive(Debug)]
pub struct Sleep {
    apart: Duration,
}

impl Sleep {
    pub fn new(apart: Duration) -> Self {
        Self { apart }
    }

    /// For how long it slept since the last look, if for [`SLEPT`] or more.
    pub fn woke(&mut self, apart: Duration) -> Option<Duration> {
        // They never go back. If they seem to, nothing can be said about this look.
        let slept = apart.checked_sub(self.apart);
        self.apart = apart;
        slept.filter(|slept| *slept >= SLEPT)
    }
}

/// Readings longer than this apart say little: this process was held up between them.
pub const HELD_UP: Duration = Duration::from_millis(100);

/// The two clocks, read one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    /// The one that stops in sleep.
    pub awake: Duration,
    /// The one that goes on.
    pub boot: Duration,
}

impl Clocks {
    /// `None` if this process was held up while it read them.
    pub fn read() -> Option<Self> {
        let before = awake()?;
        let boot = read(GOES_ON)?;
        let after = awake()?;
        Self::of(before, boot, after)
    }

    /// From the clock that goes on, read between two readings of the one that stops.
    pub fn of(before: Duration, boot: Duration, after: Duration) -> Option<Self> {
        (after.checked_sub(before)? < HELD_UP).then_some(Self {
            awake: before,
            boot,
        })
    }

    /// How far the one that goes on in sleep is ahead.
    pub fn apart(self) -> Duration {
        self.boot.saturating_sub(self.awake)
    }
}

#[cfg(target_os = "linux")]
const GOES_ON: ClockId = ClockId::Boottime;
#[cfg(target_os = "macos")]
const GOES_ON: ClockId = ClockId::Monotonic;

#[cfg(target_os = "linux")]
fn awake() -> Option<Duration> {
    read(ClockId::Monotonic)
}

/// Since the first look. Where it starts does not matter: only how the two drift apart.
#[cfg(target_os = "macos")]
fn awake() -> Option<Duration> {
    static FIRST: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    Some(FIRST.elapsed())
}

fn read(clock: ClockId) -> Option<Duration> {
    let Timespec { tv_sec, tv_nsec } = clock_gettime(clock);
    Some(Duration::new(
        tv_sec.try_into().ok()?,
        tv_nsec.try_into().ok()?,
    ))
}
