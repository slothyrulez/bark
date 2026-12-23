use std::time::Duration;

use bark_node::{Clocks, HELD_UP, SLEPT, Sleep};

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[test]
fn a_machine_that_slept_long_enough_is_told_for_how_long() {
    let mut sleep = Sleep::new(ms(100));
    assert_eq!(sleep.woke(ms(100) + SLEPT), Some(SLEPT));
}

#[test]
fn a_shorter_sleep_is_none() {
    let mut sleep = Sleep::new(ms(100));
    assert_eq!(sleep.woke(ms(99) + SLEPT), None);
}

#[test]
fn each_sleep_counts_from_the_look_before() {
    let mut sleep = Sleep::new(Duration::ZERO);
    assert_eq!(sleep.woke(SLEPT - ms(1)), None);
    assert_eq!(sleep.woke(2 * SLEPT - ms(2)), None);
    assert_eq!(sleep.woke(3 * SLEPT), Some(SLEPT + ms(2)));
}

#[test]
fn clocks_that_seem_to_go_back_are_no_sleep() {
    let mut sleep = Sleep::new(ms(10_000));
    assert_eq!(sleep.woke(ms(1_000)), None);
    assert_eq!(sleep.woke(ms(1_000) + SLEPT), Some(SLEPT));
}

#[test]
fn both_real_clocks_go_on() {
    let first = Clocks::read().unwrap();
    std::thread::sleep(ms(20));
    let then = Clocks::read().unwrap();
    assert!(then.awake >= first.awake + ms(20), "{first:?} {then:?}");
    assert!(then.boot >= first.boot + ms(20), "{first:?} {then:?}");
    // The one that stops in sleep is never ahead.
    assert!(then.boot + HELD_UP >= then.awake, "{then:?}");
}

#[test]
fn clocks_are_told_apart_by_how_far_the_one_that_goes_on_is_ahead() {
    let clocks = Clocks::of(ms(1_000), ms(61_000), ms(1_001)).unwrap();
    assert_eq!(clocks.apart(), ms(60_000));
}

#[test]
fn readings_of_a_process_that_was_held_up_say_nothing() {
    let quick = Duration::from_nanos(1);
    assert!(Clocks::of(ms(1_000), ms(2_000), ms(1_000) + HELD_UP - quick).is_some());
    assert_eq!(Clocks::of(ms(1_000), ms(2_000), ms(1_000) + HELD_UP), None);
    // Its clock does not go back.
    assert_eq!(Clocks::of(ms(1_000), ms(2_000), ms(999)), None);
}
