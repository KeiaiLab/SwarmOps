//! What SwarmOps relies on of the `signal-hook` crate's flags, where the process lives on: a
//! registered signal sets its flags and ends nothing. The file names `signal_hook` and
//! `rustix` alone, so it is a test crate of the Rattle build, where those names are the shims,
//! and of Cargo, where they are the crates themselves: both have to pass it. What ends the
//! process is in `ends.rs`, a program, since no test outlives it.
#![cfg(unix)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::flag;

/// Whose turn it is to send signals: under Cargo the tests share a process, and so its signals.
static TURN: Mutex<()> = Mutex::new(());

/// The turn, taken.
fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A flag that is off.
fn off() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Sends `signal` to this process.
fn send(signal: Signal) {
    let me = Pid::from_raw(i32::try_from(std::process::id()).unwrap()).unwrap();
    kill_process(me, signal).unwrap();
}

/// Whether `flag` is on within five seconds.
fn comes(flag: &AtomicBool) -> bool {
    let start = Instant::now();
    while !flag.load(Ordering::SeqCst) {
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// The signals SwarmOps registers, by both of their names.
const SIGNALS: [(i32, Signal); 3] = [
    (SIGINT, Signal::INT),
    (SIGTERM, Signal::TERM),
    (SIGHUP, Signal::HUP),
];

#[test]
fn a_signal_sets_its_flag_and_the_process_goes_on() {
    let _turn = turn();
    for (number, signal) in SIGNALS {
        let stop = off();
        flag::register(number, Arc::clone(&stop)).unwrap();
        assert!(!stop.load(Ordering::SeqCst));
        send(signal);
        assert!(comes(&stop), "signal {number}");
    }
}

#[test]
fn one_flag_for_three_signals_is_set_by_each() {
    let _turn = turn();
    // As `check run` registers its flag.
    let stop = off();
    for (number, _) in SIGNALS {
        flag::register(number, Arc::clone(&stop)).unwrap();
    }
    for (number, signal) in SIGNALS {
        stop.store(false, Ordering::SeqCst);
        send(signal);
        assert!(comes(&stop), "signal {number}");
    }
}

#[test]
fn every_flag_of_a_signal_is_set_and_no_other_signals() {
    let _turn = turn();
    let (first, second, other) = (off(), off(), off());
    let one = flag::register(SIGTERM, Arc::clone(&first)).unwrap();
    let two = flag::register(SIGTERM, Arc::clone(&second)).unwrap();
    flag::register(SIGHUP, Arc::clone(&other)).unwrap();
    assert_ne!(one, two);
    send(Signal::TERM);
    assert!(comes(&first));
    assert!(comes(&second));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!other.load(Ordering::SeqCst));
    send(Signal::HUP);
    assert!(comes(&other));
}

#[test]
fn a_second_signal_changes_nothing_and_a_cleared_flag_is_set_again() {
    let _turn = turn();
    let stop = off();
    flag::register(SIGINT, Arc::clone(&stop)).unwrap();
    send(Signal::INT);
    assert!(comes(&stop));
    send(Signal::INT);
    send(Signal::INT);
    std::thread::sleep(Duration::from_millis(100));
    assert!(stop.load(Ordering::SeqCst));
    // The registration is for good.
    stop.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!stop.load(Ordering::SeqCst));
    send(Signal::INT);
    assert!(comes(&stop));
}

#[test]
fn a_conditional_default_that_is_off_lets_the_signal_set_its_flag() {
    let _turn = turn();
    // As the MCP server registers its two flags, and then as it is while a run runs.
    let (stop, idle) = (off(), off());
    for (number, _) in SIGNALS {
        flag::register_conditional_default(number, Arc::clone(&idle))
            .and_then(|_| flag::register(number, Arc::clone(&stop)))
            .unwrap();
    }
    for (number, signal) in SIGNALS {
        stop.store(false, Ordering::SeqCst);
        send(signal);
        assert!(comes(&stop), "signal {number}");
        assert!(!idle.load(Ordering::SeqCst));
    }
}

#[test]
fn a_thread_started_later_registers_and_is_signalled_too() {
    let _turn = turn();
    let first = off();
    flag::register(SIGTERM, Arc::clone(&first)).unwrap();
    let theirs = off();
    let seen = Arc::clone(&theirs);
    let thread = std::thread::spawn(move || {
        flag::register(SIGHUP, Arc::clone(&seen)).unwrap();
        send(Signal::HUP);
        send(Signal::TERM);
        comes(&seen)
    });
    assert!(thread.join().unwrap());
    assert!(comes(&first));
    assert!(theirs.load(Ordering::SeqCst));
}
