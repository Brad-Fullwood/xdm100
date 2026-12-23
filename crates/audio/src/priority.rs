//! Which threads the computer serves first when it is busy.
//!
//! PipeWire's `module-rt` raises its own data threads only. The thread that mixes is ours, and at
//! the usual priority it waits in line with a compiler, which makes the sound choppy.

/// Below PipeWire's own threads, which use 83 and 88, and above every ordinary program.
const REAL_TIME: i32 = 10;

/// For the thread that mixes: it runs as soon as it has something to do.
pub fn first() {
    let wanted = libc::sched_param { sched_priority: REAL_TIME };
    // Threads that it starts, such as the one that writes a recording, are ordinary again.
    let policy = libc::SCHED_RR | libc::SCHED_RESET_ON_FORK;
    // SAFETY: 0 is the calling thread, and `wanted` lives through the call.
    if unsafe { libc::sched_setscheduler(0, policy, &wanted) } != 0 {
        eprintln!("no real-time priority for sound: {}", std::io::Error::last_os_error());
        nice(-11);
    }
}

/// For listening that must not lose sound, but may take its time.
pub fn early() {
    nice(-11);
}

/// For work that nobody waits for with a mic in their hand.
pub fn last() {
    // SAFETY: as in `nice`. A service that runs lower already must not rise.
    if unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) } < 10 {
        nice(10);
    }
}

fn nice(value: i32) {
    // SAFETY: no pointers. On Linux this is the calling thread only. Without the right to do it
    // nothing changes.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, value) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn work_in_the_background_steps_back_alone() {
        let now = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let before = now();
        let other = std::thread::spawn(move || {
            super::last();
            now()
        });
        assert_eq!((other.join().unwrap(), now()), (10.max(before), before));
    }
}
