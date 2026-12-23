//! Two machines that follow the rules, with a made-up network between them that takes its time. However
//! things cross, both have to end up with the same connection.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bark_link::{LinkError, LinkKey, LinkSecret, Upkeep};

const MINUTE: u64 = 60_000;
const DIAL: u64 = 10_000;

/// What arrives at one of the two sides.
#[derive(Debug, Clone, Copy)]
enum Event {
    /// It may be time to dial.
    Look,
    /// The other side dialled connection `id`.
    Dialled {
        id: u32,
    },
    /// The other side answers a dial.
    Answer {
        id: u32,
        is_in: bool,
    },
    /// The dial has taken too long.
    GiveUp {
        id: u32,
    },
    Closed {
        id: u32,
        is_replaced: bool,
    },
    /// It forgets everything, and the other side does not hear of it.
    Restart,
    /// It closes what it has, and dials again.
    StartOver,
}

struct Side {
    upkeep: Upkeep,
    kept: Option<u32>,
    dialling: Option<u32>,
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
    /// Of 100 connections that are closed, for how many the other side only notices the silence.
    unheard: u64,
}

impl World {
    fn new(seed: u64, slowest: u64) -> Self {
        let start = Instant::now();
        let keys = [1, 2].map(|secret| LinkSecret::from_bytes(&[secret; 32]).key());
        let side = |own: usize| Side {
            upkeep: Upkeep::new(keys[own], keys[1 - own], start),
            kept: None,
            dialling: None,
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
            unheard: 0,
        };
        for side in [0, 1] {
            let at = world.roll(2000);
            world.at(at, side, Event::Look);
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
        }
        self.now = until;
    }

    fn step(&mut self, own: usize, event: Event) {
        let now = self.start + Duration::from_millis(self.now);
        let chance = self.roll(1000) as f64 / 1000.0;
        let other = 1 - own;
        let side = &mut self.sides[own];
        match event {
            Event::Look => {}
            Event::Dialled { id } => {
                let is_in = side.upkeep.arrives(now);
                if is_in {
                    let old = side.kept.replace(id);
                    self.close(own, old, true);
                }
                self.tell(other, Event::Answer { id, is_in });
            }
            Event::Answer { id, is_in } if side.dialling == Some(id) => {
                side.dialling = None;
                if !is_in {
                    side.upkeep.failed(now, &LinkError::Replaced, chance);
                } else if side.upkeep.dialled(now) {
                    let old = side.kept.replace(id);
                    self.close(own, old, true);
                } else {
                    self.close(own, Some(id), false);
                }
            }
            Event::GiveUp { id } if side.dialling == Some(id) => {
                side.dialling = None;
                side.upkeep.failed(now, &LinkError::Silent, chance);
                self.close(own, Some(id), false);
            }
            Event::Closed { id, is_replaced } if side.dialling == Some(id) => {
                side.dialling = None;
                let why = [LinkError::Lost, LinkError::Replaced];
                side.upkeep
                    .failed(now, &why[usize::from(is_replaced)], chance);
            }
            Event::Closed { id, is_replaced } if side.kept == Some(id) => {
                side.kept = None;
                let why = [LinkError::Lost, LinkError::Replaced];
                side.upkeep
                    .ended(now, &why[usize::from(is_replaced)], chance);
            }
            // Of a dial that it has forgotten.
            Event::Answer { id, is_in: true } if side.kept != Some(id) => {
                self.close(own, Some(id), false);
            }
            Event::Answer { .. } | Event::GiveUp { .. } | Event::Closed { .. } => {}
            Event::StartOver => {
                let old = side.kept.take();
                side.dialling = None;
                side.upkeep.start_over(now);
                self.close(own, old, false);
            }
            Event::Restart => {
                let old = side.kept.take();
                side.dialling = None;
                side.upkeep = Upkeep::new(self.keys[own], self.keys[other], now);
                // The other side hears nothing from it any more, and notices after a while.
                if let Some(id) = old {
                    self.fall_silent(other, id);
                }
            }
        }
    }

    fn close(&mut self, own: usize, old: Option<u32>, is_replaced: bool) {
        let Some(id) = old else { return };
        if self.roll(100) < self.unheard {
            self.fall_silent(1 - own, id);
        } else {
            self.tell(1 - own, Event::Closed { id, is_replaced });
        }
    }

    fn fall_silent(&mut self, side: usize, id: u32) {
        let at = self.now + 15_000 + self.roll(5_000);
        let is_replaced = false;
        self.at(at, side, Event::Closed { id, is_replaced });
    }

    /// Dials if it is time, or looks again when it is.
    fn look(&mut self, own: usize) {
        let now = self.start + Duration::from_millis(self.now);
        let Some(due) = self.sides[own].upkeep.dial_at() else {
            return;
        };
        if due > now {
            let wait = due.duration_since(now).as_millis() as u64 + 1;
            self.at(self.now + wait, own, Event::Look);
            return;
        }
        self.count += 1;
        let id = self.count;
        let side = &mut self.sides[own];
        side.upkeep.dials();
        side.dialling = Some(id);
        side.dials += 1;
        self.tell(1 - own, Event::Dialled { id });
        self.at(self.now + DIAL, own, Event::GiveUp { id });
    }

    fn kept(&self) -> [Option<u32>; 2] {
        [self.sides[0].kept, self.sides[1].kept]
    }
}

#[test]
fn both_end_up_with_the_same_connection_whatever_crosses() {
    for seed in 0..20_000 {
        // Up to a network so slow that some dials take too long.
        let slowest = [5, 300, 2000, 4900, 7000][seed as usize % 5];
        let mut world = World::new(seed, slowest);
        world.unheard = [0, 10, 50][seed as usize % 3];
        for _ in 0..seed % 4 {
            let (time, side) = (world.roll(MINUTE), world.roll(2) as usize);
            let event = [Event::Restart, Event::StartOver][world.roll(2) as usize];
            world.at(time, side, event);
        }
        world.run(6 * MINUTE);
        let kept = world.kept();
        // On the slowest network a dial may still fail now and then.
        if slowest < 5000 {
            assert!(kept[0].is_some(), "{seed}: {kept:?}");
            assert_eq!(kept[0], kept[1], "{seed}");
            let dials = world.sides.each_ref().map(|side| side.dials);
            world.run(16 * MINUTE);
            assert_eq!(world.kept(), kept, "{seed}: it stays");
            assert_eq!(world.sides.each_ref().map(|side| side.dials), dials);
            assert!(dials.iter().all(|dials| *dials < 20), "{seed}: {dials:?}");
        } else {
            let dials = world.sides.iter().map(|side| side.dials).max();
            assert!(dials < Some(60), "{seed}: {dials:?}");
        }
    }
}

/// Else each side could close the one that the other keeps, and they would begin again.
#[test]
fn once_they_agree_neither_is_ever_without_a_connection() {
    for seed in 0..5_000 {
        let mut world = World::new(seed, [5, 300, 2000, 4900][seed as usize % 4]);
        let mut agreed = false;
        for time in (0..MINUTE).step_by(20) {
            world.run(time);
            let kept = world.kept();
            agreed |= kept[0].is_some() && kept[0] == kept[1];
            assert!(
                !agreed || !kept.contains(&None),
                "{seed} at {time}: {kept:?}"
            );
        }
        assert!(agreed, "{seed}");
    }
}

/// How soon two that restarted at some moment are connected again.
#[test]
fn a_restart_costs_seconds_and_not_minutes() {
    let mut longest = 0;
    for seed in 0..5_000 {
        let mut world = World::new(seed, 100);
        world.run(MINUTE);
        let restart = MINUTE + world.roll(1000);
        let side = world.roll(2) as usize;
        world.at(restart, side, Event::Restart);
        world.run(restart);
        while world.kept()[0].is_none() || world.kept()[0] != world.kept()[1] {
            let next = world.now + 50;
            world.run(next);
            assert!(world.now < 3 * MINUTE, "{seed}: {:?}", world.kept());
        }
        longest = longest.max(world.now - restart);
    }
    assert!(longest < 1000, "{longest} ms");
}
