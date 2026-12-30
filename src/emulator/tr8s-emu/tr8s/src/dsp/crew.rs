//! Threads that help run the DSPs live. They only make a round quicker: the thread that starts it does
//! all they don't get to, so one that macOS wakes late costs nothing but its help.

use super::live::{PAIRS, Round};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::*};
use std::thread::JoinHandle;

/// Below this many samples, a round is over before the others are awake.
const WORTH: u64 = 16;
/// In `Desk::state`, that there is a round to join. The bits below count those who have.
const OPEN: u32 = 1 << 31;

struct Desk {
    state: AtomicU32,
    round: AtomicPtr<()>,
    quit: AtomicBool,
}

pub struct Crew {
    desk: Arc<Desk>,
    hands: Vec<JoinHandle<()>>,
}

/// Runs a round, with the crew's help if there is one.
pub fn run(round: &Round, crew: Option<&Crew>) {
    let Some(crew) = crew.filter(|_| round.count >= WORTH) else { return round.work(0) };
    /// Waits until nobody uses the round, even if this thread panics.
    struct Close<'a>(&'a Desk);
    impl Drop for Close<'_> {
        fn drop(&mut self) {
            self.0.state.fetch_and(!OPEN, AcqRel);
            while self.0.state.load(Acquire) != 0 {
                std::hint::spin_loop();
            }
        }
    }
    crew.desk.round.store(round as *const Round as *mut (), Relaxed);
    crew.desk.state.store(OPEN, Release);
    let _close = Close(&crew.desk);
    crew.hands.iter().for_each(|h| h.thread().unpark());
    round.work(0);
}

impl Crew {
    /// `prepare` runs first on each thread, for its priority. Nothing if there can be no threads.
    pub fn new(prepare: fn()) -> Option<Crew> {
        let desk = Arc::new(Desk { state: 0.into(), round: Default::default(), quit: false.into() });
        let mut crew = Crew { desk, hands: vec![] };
        for first in 1..PAIRS {
            let desk = crew.desk.clone();
            let hand = std::thread::Builder::new().name(format!("DSPs {} and {}", 2 * first, 2 * first + 1));
            crew.hands.push(hand.spawn(move || { prepare(); help(&desk, first) }).ok()?);
        }
        Some(crew)
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        self.desk.quit.store(true, Release);
        for hand in self.hands.drain(..) {
            hand.thread().unpark();
            // It panicked only if a round did, which has been told.
            let _ = hand.join();
        }
    }
}

fn help(desk: &Desk, first: usize) {
    /// Counts this thread out again.
    struct Leave<'a>(&'a Desk);
    impl Drop for Leave<'_> {
        fn drop(&mut self) {
            self.0.state.fetch_sub(1, AcqRel);
        }
    }
    while !desk.quit.load(Acquire) {
        if desk.state.try_update(AcqRel, Acquire, |s| (s & OPEN != 0).then_some(s + 1)).is_err() {
            std::thread::park();
            continue;
        }
        let _leave = Leave(desk);
        // Another thread may have translated code since.
        #[cfg(target_arch = "aarch64")]
        unsafe { std::arch::asm!("isb") };
        // Counted in, so the round stays until this thread leaves.
        unsafe { &*(desk.round.load(Acquire) as *const Round) }.work(first);
    }
}
