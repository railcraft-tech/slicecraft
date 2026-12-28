//! The ordered, bounded, parallel layer pipeline every resin writer uses.
//!
//! A producer hands out layers in order. Workers make and encode them in
//! parallel. The calling thread writes them in order. A fixed number of
//! tickets bounds how many layers exist at once, so memory stays at a few
//! encoded layers per worker however tall the print is.

use std::collections::BTreeMap;
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use slicecraft_domain::resin::LayerStats;

use crate::task::Task;

/// Make `count` layers with `make` on `threads` workers, and hand them to
/// `write` in index order. `prepare` runs on the producer thread, in order,
/// and its result goes to `make`; it is where sequential state lives. Each
/// worker keeps one `state()` for its layers: buffers worth reusing.
///
/// `what` names the work in the progress `task` hears. A stopped task ends
/// the run with an error before the next layer is written.
pub fn run<S, P, M, W, T>(
    count: u32,
    threads: usize,
    (task, what): (&Task, &str),
    state: impl Fn() -> S + Sync,
    mut prepare: P,
    make: M,
    mut write: W,
) -> Result<()>
where
    T: Send,
    P: FnMut(u32) -> T + Send,
    M: Fn(&mut S, u32, T) -> Result<(Vec<u8>, LayerStats)> + Sync,
    W: FnMut(u32, Vec<u8>, LayerStats) -> Result<()>,
{
    let threads = threads.max(1);
    let in_flight = threads * 3;
    std::thread::scope(|scope| -> Result<()> {
        let (work_tx, work_rx) = sync_channel::<(u32, T)>(threads);
        let (done_tx, done_rx) = sync_channel::<(u32, Result<(Vec<u8>, LayerStats)>)>(in_flight);
        let (ticket_tx, ticket_rx) = sync_channel::<()>(in_flight);
        for _ in 0..in_flight {
            ticket_tx.send(()).expect("tickets fit");
        }
        scope.spawn(move || {
            for index in 0..count {
                if ticket_rx.recv().is_err() {
                    return;
                }
                let job = prepare(index);
                if work_tx.send((index, job)).is_err() {
                    return;
                }
            }
        });
        let work_rx = Arc::new(Mutex::new(work_rx));
        for _ in 0..threads {
            let work_rx: Arc<Mutex<Receiver<(u32, T)>>> = Arc::clone(&work_rx);
            let done_tx = done_tx.clone();
            let (make, state) = (&make, &state);
            scope.spawn(move || {
                let mut own = state();
                loop {
                    let next = work_rx
                        .lock()
                        .map_err(|_| ())
                        .and_then(|rx| rx.recv().map_err(|_| ()));
                    let Ok((index, job)) = next else { return };
                    // A panic must reach the writer as an error: it waits for
                    // this layer, and would wait for ever.
                    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        make(&mut own, index, job)
                    }))
                    .unwrap_or_else(|_| Err(anyhow!("layer {index}: the slicing worker crashed")));
                    if done_tx.send((index, made)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done_tx);
        let mut pending = BTreeMap::new();
        let mut next = 0u32;
        while next < count {
            let (index, result) = done_rx
                .recv()
                .map_err(|_| anyhow!("a slicing worker stopped"))?;
            task.check()?;
            pending.insert(index, result?);
            while let Some((data, stats)) = pending.remove(&next) {
                write(next, data, stats)?;
                next += 1;
                task.layers(what, next, count);
                // A closed ticket channel only means the producer is done.
                let _ = ticket_tx.send(());
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_are_written_in_order_whatever_finishes_first() {
        let mut seen = Vec::new();
        run(
            200,
            8,
            (&Task::FREE, "making"),
            || (),
            |i| i * 2,
            |(), i, doubled| {
                if i % 7 == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                Ok((vec![(doubled / 2) as u8], LayerStats::default()))
            },
            |i, data, _| {
                assert_eq!(data[0], i as u8);
                seen.push(i);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen, (0..200).collect::<Vec<_>>());
    }

    #[test]
    fn a_worker_panic_is_an_error_not_a_hang() {
        let result = run(
            50,
            4,
            (&Task::FREE, "making"),
            || (),
            |_| (),
            |(), i, ()| {
                if i == 5 {
                    panic!("boom");
                }
                Ok((Vec::new(), LayerStats::default()))
            },
            |_, _, _| Ok(()),
        );
        assert!(result.unwrap_err().to_string().contains("layer 5"));
    }

    #[test]
    fn a_worker_error_stops_the_run() {
        let result = run(
            100,
            4,
            (&Task::FREE, "making"),
            || (),
            |_| (),
            |(), i, ()| {
                if i == 50 {
                    Err(anyhow!("boom"))
                } else {
                    Ok((Vec::new(), LayerStats::default()))
                }
            },
            |_, _, _| Ok(()),
        );
        assert_eq!(result.unwrap_err().to_string(), "boom");
    }

    #[test]
    fn a_cancelled_task_stops_the_run_and_progress_counts_written_layers() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let heard = Arc::new(AtomicU32::new(0));
        let (to, seen) = (Arc::clone(&heard), Arc::clone(&heard));
        let task = Task::default()
            .heard_by(Arc::new(move |p| {
                if let crate::task::Progress::Layers { done, .. } = p {
                    to.store(done, Ordering::Relaxed);
                }
            }))
            .cancelled_by(Arc::new(move || seen.load(Ordering::Relaxed) >= 10));
        let mut written = 0;
        let result = run(
            1000,
            4,
            (&task, "making"),
            || (),
            |_| (),
            |(), _, ()| Ok((Vec::new(), LayerStats::default())),
            |_, _, _| {
                written += 1;
                Ok(())
            },
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "stopped: the caller cancelled it"
        );
        assert!((10..1000).contains(&written), "{written}");
    }
}
