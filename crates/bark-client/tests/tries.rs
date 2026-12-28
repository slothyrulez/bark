//! How often a session is woken for the same mail when nobody knows whether it was told. Nothing here waits: the times are
//! made up.

use std::time::{Duration, Instant};

use bark_client::{NOT_YET, Tries, Try};

const SECOND: Duration = Duration::from_secs(1);

/// Mail that has come, and the first wake for it, which ended now without an answer.
fn once() -> (Tries, Instant) {
    let mut tries = Tries::default();
    let now = Instant::now();
    assert_eq!(tries.next(now), Try::Nothing, "no mail");
    tries.mail(Some(1));
    assert_eq!(tries.next(now), Try::Now);
    tries.unanswered(now);
    (tries, now)
}

/// Three of them, a minute apart, and the node has heard that the mail counts as told.
fn enough() -> (Tries, Instant) {
    let (mut tries, mut now) = once();
    for _ in 0..2 {
        assert!(tries.goes_on());
        now += NOT_YET;
        assert_eq!(tries.next(now), Try::Now);
        tries.unanswered(now);
    }
    assert_eq!(tries.next(now), Try::Enough);
    tries.told();
    assert!(!tries.goes_on());
    (tries, now)
}

/// Whatever happens to such mail, but not that it is listed or that more comes.
fn all_but_a_list(tries: &mut Tries) {
    tries.called();
    tries.would_wake();
}

#[test]
fn there_is_a_minute_between_two_wakes() {
    let (mut tries, first) = once();
    for second in 0..60 {
        let now = first + SECOND * second;
        assert_eq!(tries.next(now), Try::At(first + NOT_YET), "{second}");
        // It does not speed anything up.
        all_but_a_list(&mut tries);
    }
    assert_eq!(tries.next(first + NOT_YET), Try::Now);
    assert_eq!(tries.next(first + NOT_YET * 100), Try::Now);
    let second = first + NOT_YET * 3;
    tries.unanswered(second);
    assert_eq!(tries.last(), Some(second));
    assert_eq!(tries.next(second), Try::At(second + NOT_YET));
}

#[test]
fn after_three_it_is_enough_however_long_that_took() {
    let (mut tries, first) = once();
    tries.unanswered(first + NOT_YET);
    tries.unanswered(first + NOT_YET * 9);
    for minute in [9, 10, 1000] {
        assert_eq!(tries.next(first + NOT_YET * minute), Try::Enough);
        all_but_a_list(&mut tries);
    }
}

/// Nobody is asked for ever, also when the extension has said "no" before and then woke the session.
#[test]
fn one_no_may_pass_after_a_wake_without_an_answer_and_the_next_one_counts() {
    assert!(!Tries::default().may_pass(), "before any wake");
    let (mut tries, _) = once();
    for _ in 0..2 {
        tries.asks_anew();
        assert!(tries.may_pass());
        for _ in 0..3 {
            assert!(!tries.may_pass());
        }
    }
}

/// It needs both, in any order, and a minute as between the others.
#[test]
fn one_more_comes_after_a_later_call_when_the_extension_says_that_it_wakes() {
    for call_first in [true, false] {
        let (mut tries, third) = enough();
        assert!(tries.waits_for_a_call());
        let late = third + NOT_YET * 100;
        assert_eq!(tries.next(late), Try::Nothing);
        match call_first {
            true => tries.called(),
            false => tries.would_wake(),
        }
        assert_eq!(tries.next(late), Try::Nothing, "{call_first}");
        all_but_a_list(&mut tries);
        assert_eq!(tries.next(third + SECOND), Try::At(third + NOT_YET));
        assert_eq!(tries.next(late), Try::Now);
    }
}

/// What came before the third one ended says nothing about it: both have to come after it.
#[test]
fn a_call_from_before_the_third_one_is_not_a_later_one() {
    for only_call in [true, false] {
        let (mut tries, first) = once();
        tries.unanswered(first + NOT_YET);
        all_but_a_list(&mut tries);
        let third = first + NOT_YET * 2;
        tries.unanswered(third);
        tries.told();
        assert_eq!(tries.next(third + NOT_YET), Try::Nothing);
        match only_call {
            true => tries.called(),
            false => tries.would_wake(),
        }
        assert_eq!(tries.next(third + NOT_YET), Try::Nothing, "{only_call}");
    }
}

#[test]
fn a_fifth_never_comes() {
    let (mut tries, third) = enough();
    all_but_a_list(&mut tries);
    let fourth = third + NOT_YET;
    assert_eq!(tries.next(fourth), Try::Now);
    tries.unanswered(fourth);
    assert!(!tries.waits_for_a_call());
    for minute in 0..1000 {
        all_but_a_list(&mut tries);
        assert_eq!(tries.next(fourth + NOT_YET * minute), Try::Nothing);
    }
}

/// Then the session knows of its mail, whenever that is.
#[test]
fn a_list_ends_it() {
    let (first, now) = once();
    let (third, later) = enough();
    for (mut tries, now) in [(first, now), (third, later)] {
        tries.is_over();
        all_but_a_list(&mut tries);
        assert!(!tries.goes_on() && !tries.waits_for_a_call());
        assert_eq!(tries.next(now + NOT_YET * 100), Try::Nothing);
        // Whether the extension wakes is asked a minute after this.
        assert_eq!(tries.last(), Some(now));
        // The next mail does not wait for that.
        tries.mail(Some(1));
        assert_eq!(tries.next(now), Try::Now);
    }
}

/// A node that was started again tells of the same mail: neither the count nor the minute starts anew.
#[test]
fn mail_that_another_node_tells_of_is_the_same_mail() {
    let (mut tries, first) = once();
    tries.mail(Some(1));
    assert_eq!(tries.next(first), Try::At(first + NOT_YET));
    tries.unanswered(first + NOT_YET);
    tries.mail(Some(1));
    let third = first + NOT_YET * 2;
    tries.unanswered(third);
    // It ended before it heard that this is enough.
    tries.mail(Some(1));
    assert_eq!(tries.next(third + NOT_YET), Try::Enough);
}

/// A later one may have come while a node was started again, before one has heard that the first counts as told. It waits
/// for the minute, because the session may have been told a moment ago.
#[test]
fn a_later_message_is_new_mail() {
    let (mut tries, first) = once();
    tries.unanswered(first + NOT_YET);
    let mut last = first + NOT_YET * 2;
    tries.unanswered(last);
    tries.mail(Some(3));
    for _ in 0..3 {
        assert_eq!(tries.next(last), Try::At(last + NOT_YET));
        last += NOT_YET;
        assert_eq!(tries.next(last), Try::Now);
        tries.unanswered(last);
        tries.mail(Some(3));
    }
    // The later one has run out, and what is left is no new mail. Nor is it when a node tells of both again.
    for older in [1, 2, 3] {
        tries.mail(Some(older));
        assert_eq!(tries.next(last + NOT_YET), Try::Enough, "{older}");
    }
    tries.mail(Some(4));
    assert_eq!(tries.next(last + NOT_YET), Try::Now);
}

/// Then nobody knows whether there is a later one, and it is the same mail until a node has heard that it counts as told.
#[test]
fn an_older_node_does_not_say_which_message_is_the_newest() {
    for [before, after] in [[None, None], [None, Some(2)], [Some(1), None]] {
        let mut tries = Tries::default();
        let mut now = Instant::now();
        tries.mail(before);
        for _ in 0..3 {
            assert_eq!(tries.next(now), Try::Now);
            tries.unanswered(now);
            now += NOT_YET;
        }
        tries.mail(after);
        assert_eq!(tries.next(now), Try::Enough, "{before:?}, {after:?}");
    }
}

/// Once the last node has heard, what one tells of is new, and has its own three.
#[test]
fn new_mail_starts_anew() {
    let (mut tries, third) = enough();
    let mut now = third;
    for _ in 0..3 {
        tries.mail(Some(1));
        assert_eq!(tries.next(now), Try::Now);
        tries.unanswered(now);
        now += NOT_YET;
    }
    assert_eq!(tries.next(now), Try::Enough);
}
