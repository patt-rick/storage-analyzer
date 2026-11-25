//! The thread pool a daily scan runs on (Decision 14): every worker in
//! Windows background mode, and every program a worker starts (git) below
//! normal priority. A pool is built per scan and dropped after it.

use rayon::{ThreadPool, ThreadPoolBuilder};

/// Half the cores, at least 1, at most 4: a background scan shares the
/// machine (and its memory) with whatever the user is doing.
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 6
fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 6
pub fn pool() -> Result<ThreadPool, String> {
    ThreadPoolBuilder::new()
        .num_threads(workers())
        .thread_name(|i| format!("sweep-bg-{i}"))
        .start_handler(|_| {
            crate::platform::enter_background_mode();
            crate::proc::mark_background_thread();
        })
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    #[test]
    fn every_worker_is_marked_and_in_background_mode() {
        let pool = pool().unwrap();
        // Nested parallel work (the walk, sizing) stays on the pool.
        assert!(pool.install(|| (0..256).into_par_iter().all(|_| crate::proc::on_background_thread())));
        let modes = pool.broadcast(|_| !crate::platform::enter_background_mode());
        assert!(modes.iter().all(|already| *already), "every worker is already in background mode");
    }

    #[test]
    fn worker_count_stays_small() {
        assert!((1..=4).contains(&workers()));
    }
}
