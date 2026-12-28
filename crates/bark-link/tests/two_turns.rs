//! Two machines that both want files of each other, with a made-up network between them that takes its
//! time. However things cross, one transfer runs at a time, and nobody waits for ever.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bark_link::{LinkError, LinkKey, LinkSecret, Turns};

const MINUTE: u64 = 60_000;
const DIAL: u64 = 10_000;

/// What arrives at one of the two sides.
#[derive(Debug, Clone, Copy)]
enum Event {
    /// It may be time to dial.
    Look,
    /// There are this many more messages with files for it.
    Wants(u32),
    /// The other side dialled connection `id`.
    Dialled {
        id: u32,
    },
    /// The other side answers a dial.
    Answer {
        id: u32,
        is_in: bool,
    },
    /// The other side asks over `id`.
    Asked {
        id: u32,
    },
    /// The dial has taken too long.
    GiveUp {
        id: u32,
    },
    /// All that this side fetches over `id` is there.
    Whole {
        id: u32,
    },
    Closed {
        id: u32,
    },
    /// It forgets everything but what it wants, and the other side does not hear of it.
    Restart,
    /// It closes what it has, and begins again.
    StartOver,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    id: u32,
    /// This side fetches.
    is_ours: bool,
}

struct Side {
    turns: Turns,
    held: Option<Held>,
    dialling: Option<u32>,
    wants: u32,
    dials: u32,
}

struct World {
    keys: [LinkKey; 2],
    start: Instant,
    now: u64,
    /// By time, and by number, so that nothing takes the place of another.
    events: BTreeMap<(u64, u32), (usize, Event)>,
    count: u32,
    sides: [Side; 2],
    dice: u64,
    /// The longest that something takes from one side to the other.
    slowest: u64,
    /// How long the files of one message take.
    files: u64,
    /// Of 100 connections that are closed, for how many the other side only notices the silence.
    unheard: u64,
    /// Who fetched the files of a message, one after the other.
    whole: Vec<usize>,
    /// Transfers that ended before all was there.
    broken: u32,
    /// Whether both sides ever fetched at the same time.
    were_two: bool,
}

impl World {
    fn new(seed: u64, slowest: u64, wants: [u32; 2]) -> Self {
        let start = Instant::now();
        let keys = [1, 2].map(|secret| LinkSecret::from_bytes(&[secret; 32]).key());
        let side = |own: usize| Side {
            turns: Turns::new(keys[own], keys[1 - own], start),
            held: None,
            dialling: None,
            wants: 0,
            dials: 0,
        };
        let mut world = Self {
            keys,
            start,
            now: 0,
            events: BTreeMap::new(),
            count: 0,
            sides: [side(0), side(1)],
            dice: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            slowest,
            files: 1000,
            unheard: 0,
            whole: Vec::new(),
            broken: 0,
            were_two: false,
        };
        for side in [0, 1] {
            let at = world.roll(2000);
            world.at(at, side, Event::Wants(wants[side]));
        }
        world
    }

    fn roll(&mut self, below: u64) -> u64 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice >> 16) % below.max(1)
    }

    fn at(&mut self, time: u64, side: usize, event: Event) {
        self.count += 1;
        self.events.insert((time, self.count), (side, event));
    }

    fn tell(&mut self, side: usize, event: Event) {
        let time = self.now + 1 + self.roll(self.slowest);
        self.at(time, side, event);
    }

    fn run(&mut self, until: u64) {
        while let Some(first) = self.events.first_entry() {
            if first.key().0 > until {
                break;
            }
            let ((time, _), (side, event)) = first.remove_entry();
            self.now = time;
            self.step(side, event);
            self.look(side);
            let both = self.sides.iter();
            self.were_two |= both.filter_map(|it| it.held).all(|it| it.is_ours)
                && self.sides.iter().all(|it| it.held.is_some());
        }
        self.now = until;
    }

    /// Until nobody wants anything any more. How long that took.
    fn run_to_the_end(&mut self, at_most: u64) -> u64 {
        while self.now < at_most {
            self.run(self.now + 50);
            let is_known = self.now > 2000;
            if is_known && self.sides.iter().all(|it| it.wants == 0) {
                return self.now;
            }
        }
        let wants = self.sides.each_ref().map(|it| it.wants);
        panic!("they still want {wants:?} after {at_most} ms");
    }

    fn step(&mut self, own: usize, event: Event) {
        let now = self.start + Duration::from_millis(self.now);
        let chance = self.roll(1000) as f64 / 1000.0;
        let other = 1 - own;
        let side = &mut self.sides[own];
        let holds = |id| move |it: &Held| it.id == id;
        match event {
            Event::Look => {}
            Event::Wants(more) => side.wants += more,
            Event::Dialled { id } => {
                let is_in = side.turns.arrives();
                if is_in {
                    let is_ours = false;
                    let old = side.held.replace(Held { id, is_ours });
                    self.close(own, old);
                }
                self.tell(other, Event::Answer { id, is_in });
            }
            Event::Answer { id, is_in } if side.dialling == Some(id) => {
                side.dialling = None;
                let new = Held { id, is_ours: true };
                if !is_in {
                    side.turns.failed(now, &LinkError::Busy, chance);
                } else if side.turns.dialled() {
                    let old = side.held.replace(new);
                    self.close(own, old);
                    self.at(self.now + self.files, own, Event::Whole { id });
                    for part in 0..10 {
                        let at = self.now + self.files * part / 10 + 1 + self.roll(self.slowest);
                        self.at(at, other, Event::Asked { id });
                    }
                } else {
                    self.close(own, Some(new));
                }
            }
            Event::Asked { id } if side.held.as_ref().is_some_and(holds(id)) => side.turns.asked(),
            Event::GiveUp { id } if side.dialling == Some(id) => {
                side.dialling = None;
                side.turns.failed(now, &LinkError::Silent, chance);
                self.close(own, Some(Held { id, is_ours: true }));
            }
            Event::Whole { id } if side.held.as_ref().is_some_and(holds(id)) => {
                let old = side.held.take();
                side.wants -= 1;
                side.turns.ended(now, None, chance);
                self.whole.push(own);
                self.close(own, old);
            }
            Event::Closed { id } if side.dialling == Some(id) => {
                side.dialling = None;
                side.turns.failed(now, &LinkError::Lost, chance);
            }
            Event::Closed { id } if side.held.as_ref().is_some_and(holds(id)) => {
                let is_ours = side.held.take().is_some_and(|it| it.is_ours);
                self.broken += u32::from(is_ours);
                side.turns.ended(now, Some(&LinkError::Lost), chance);
            }
            // Of a dial that it has forgotten.
            Event::Answer { id, is_in: true } if !side.held.as_ref().is_some_and(holds(id)) => {
                self.close(own, Some(Held { id, is_ours: true }));
            }
            Event::Answer { .. }
            | Event::Asked { .. }
            | Event::GiveUp { .. }
            | Event::Whole { .. }
            | Event::Closed { .. } => {}
            Event::StartOver => {
                let old = side.held.take();
                side.dialling = None;
                side.turns.start_over(now);
                self.close(own, old);
            }
            Event::Restart => {
                let old = side.held.take();
                side.dialling = None;
                side.turns = Turns::new(self.keys[own], self.keys[other], now);
                if let Some(Held { id, .. }) = old {
                    self.fall_silent(other, id);
                }
            }
        }
    }

    fn close(&mut self, own: usize, old: Option<Held>) {
        let Some(Held { id, .. }) = old else { return };
        if self.roll(100) < self.unheard {
            self.fall_silent(1 - own, id);
        } else {
            self.tell(1 - own, Event::Closed { id });
        }
    }

    fn fall_silent(&mut self, side: usize, id: u32) {
        let at = self.now + 15_000 + self.roll(5_000);
        self.at(at, side, Event::Closed { id });
    }

    /// Dials if it wants something and it is time, or looks again when it is.
    fn look(&mut self, own: usize) {
        let now = self.start + Duration::from_millis(self.now);
        let side = &mut self.sides[own];
        let Some(due) = side.turns.dial_at().filter(|_| side.wants > 0) else {
            return;
        };
        if due > now {
            let wait = due.duration_since(now).as_millis() as u64 + 1;
            self.at(self.now + wait, own, Event::Look);
            return;
        }
        self.count += 1;
        let id = self.count;
        side.turns.dials();
        side.dialling = Some(id);
        side.dials += 1;
        self.tell(1 - own, Event::Dialled { id });
        self.at(self.now + DIAL, own, Event::GiveUp { id });
    }
}

#[test]
fn all_arrives_whatever_crosses_and_whoever_restarts() {
    for seed in 0..20_000 {
        let slowest = [5, 300, 2000, 4900][seed as usize % 4];
        let wants = [seed as u32 % 5, seed as u32 / 5 % 5];
        let mut world = World::new(seed, slowest, wants);
        world.unheard = [0, 10, 50][seed as usize % 3];
        for _ in 0..seed % 4 {
            let (time, side) = (world.roll(MINUTE / 2), world.roll(2) as usize);
            let event = [Event::Restart, Event::StartOver][world.roll(2) as usize];
            world.at(time, side, event);
        }
        world.run_to_the_end(15 * MINUTE);
        let end = world.now;
        world.run(end + MINUTE);
        assert_eq!(
            world.sides.each_ref().map(|it| it.held),
            [None; 2],
            "{seed}"
        );
        let dials = world.sides.each_ref().map(|it| it.dials);
        assert!(dials.iter().all(|it| *it < 60), "{seed}: {dials:?}");
    }
}

#[test]
fn one_transfer_runs_at_a_time_and_nothing_disturbs_it() {
    for seed in 0..20_000 {
        let slowest = [5, 300, 2000, 4900][seed as usize % 4];
        let mut world = World::new(seed, slowest, [5, 5]);
        world.files = [10, 1000, 8000][seed as usize % 3];
        world.run_to_the_end(15 * MINUTE);
        assert!(!world.were_two, "{seed}: both fetched at once");
        assert_eq!(world.broken, 0, "{seed}");
        // One for each that it fetches, one for each that it gives, and some that cross.
        let dials = world.sides.each_ref().map(|it| it.dials);
        assert!(dials.iter().all(|it| *it < 20), "{seed}: {dials:?}");
    }
}

#[test]
fn a_machine_that_wants_much_does_not_shut_out_the_other() {
    for seed in 0..5_000 {
        let much = seed as usize % 2;
        let mut wants = [3, 3];
        wants[much] = 100;
        let slowest = [5, 100, 300][seed as usize % 3];
        let mut world = World::new(seed, slowest, wants);
        world.run_to_the_end(15 * MINUTE);
        let last = world.whole.iter().rposition(|it| *it != much).unwrap();
        // Up to two seconds pass before it wants anything.
        assert!(last < 10, "{seed}: {:?}", &world.whole[..=last]);
    }
}

/// Whose turn it is costs a dial, and not a wait.
#[test]
fn no_time_is_lost_between_two_transfers() {
    for seed in 0..5_000 {
        let wants = [[50, 0], [0, 50], [25, 25]][seed as usize % 3];
        let slowest = 100;
        let mut world = World::new(seed, slowest, wants);
        // Small files are there before the answer to a dial that was sent meanwhile.
        world.files = [1000, 100, 1][seed as usize / 3 % 3];
        let took = world.run_to_the_end(15 * MINUTE);
        let each = world.files + 5 * slowest;
        assert!(took < 2000 + 50 * each, "{seed}: {took} ms");
    }
}
