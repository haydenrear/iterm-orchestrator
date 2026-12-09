//! Process-wide cap on the daemon's subprocess spawns (issue #39).
//!
//! Every `osascript`, `ps`, `lsof`, `pgrep`, `gh`, `git` and `docker` the daemon runs on its own
//! first takes a slot here, and slots are at least [`MIN_GAP`] apart. On 2026-12-09 WindowServer
//! died after 41 h of the daemon registering ~2 `osascript` GUI processes a second (plus a
//! `ps` and an `lsof` per pane every 3 s). The daemon's own background work is meant to run
//! about once a minute and never more than once a second.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The smallest gap between two subprocess spawns.
pub const MIN_GAP: Duration = Duration::from_secs(1);

static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);

/// Turn the cap on. The daemon does at startup; short-lived CLI runs (hooks, one-off commands)
/// spawn a handful of processes once and must not be slowed down by it.
pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

/// Reserve the next slot at or after `now`, at least `gap` after the last reservation. Returns
/// how long the caller must wait before spawning.
fn reserve(next: &mut Option<Instant>, now: Instant, gap: Duration) -> Duration {
    let at = match *next {
        Some(t) if t > now => t,
        _ => now,
    };
    *next = Some(at + gap);
    at - now
}

fn take() -> Duration {
    if !ON.load(Ordering::Relaxed) {
        return Duration::ZERO;
    }
    let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    reserve(&mut next, Instant::now(), MIN_GAP)
}

/// Wait for a spawn slot. Call right before spawning a subprocess.
pub async fn spawn_slot() {
    let wait = take();
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

/// [`spawn_slot`] for synchronous callers. Never call it while holding a lock other tasks wait
/// on (use [`try_spawn_slot`] there). On a multi-thread tokio worker the wait goes through
/// `block_in_place`, so the runtime moves its other tasks off this thread instead of stalling.
pub fn spawn_slot_blocking() {
    let wait = take();
    if wait.is_zero() {
        return;
    }
    let on_worker = tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if on_worker {
        tokio::task::block_in_place(|| std::thread::sleep(wait));
    } else {
        std::thread::sleep(wait);
    }
}

/// Take a slot only if one is free right now; never waits. For callers that hold a lock and
/// can retry later.
pub fn try_spawn_slot() -> bool {
    if !ON.load(Ordering::Relaxed) {
        return true;
    }
    let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    try_reserve(&mut next, Instant::now(), MIN_GAP)
}

fn try_reserve(next: &mut Option<Instant>, now: Instant, gap: Duration) -> bool {
    if next.is_some_and(|t| t > now) {
        return false;
    }
    *next = Some(now + gap);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_spaced_by_the_gap() {
        let gap = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut next = None;
        assert_eq!(reserve(&mut next, t0, gap), Duration::ZERO);
        // Two more callers at the same instant queue one and two gaps out.
        assert_eq!(reserve(&mut next, t0, gap), gap);
        assert_eq!(reserve(&mut next, t0, gap), 2 * gap);
        // A caller after the queue drained goes at once.
        let later = t0 + 10 * gap;
        assert_eq!(reserve(&mut next, later, gap), Duration::ZERO);
    }

    #[test]
    fn try_reserve_never_waits_and_respects_the_queue() {
        let gap = Duration::from_secs(1);
        let t0 = Instant::now();
        let mut next = None;
        assert!(try_reserve(&mut next, t0, gap));
        // The slot is taken: a try in the same second fails and does not extend the queue.
        assert!(!try_reserve(&mut next, t0, gap));
        assert_eq!(next, Some(t0 + gap));
        // A queued blocking caller pushes it further out.
        assert_eq!(reserve(&mut next, t0, gap), gap);
        assert!(!try_reserve(&mut next, t0 + gap, gap));
        assert!(try_reserve(&mut next, t0 + 2 * gap, gap));
    }

    #[test]
    fn blocking_slot_inside_a_multi_thread_runtime_does_not_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            tokio::spawn(async { spawn_slot_blocking() }).await.unwrap();
        });
    }

    #[test]
    fn a_burst_of_n_spawns_takes_at_least_n_minus_one_gaps() {
        let gap = Duration::from_millis(1000);
        let t0 = Instant::now();
        let mut next = None;
        let waits: Vec<Duration> = (0..30).map(|_| reserve(&mut next, t0, gap)).collect();
        assert_eq!(*waits.last().unwrap(), 29 * gap);
        assert!(waits.windows(2).all(|w| w[1] - w[0] == gap));
    }
}
