//! An ordered, bounded, parallel map for work that comes as a stream: the big
//! 3MF entries, the layers of G-code.
//!
//! The calling thread produces jobs in order and consumes their results in
//! the same order; workers do the work in between. At most three jobs per
//! worker exist at once, so memory stays flat however long the stream is.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;

use anyhow::{anyhow, Result};

/// The workers to use: one per core.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Run `work` over the jobs `next` hands out, on `threads` workers, and give
/// the results to `consume` in job order. `next` and `consume` run on the
/// calling thread. The first error, in job order, stops everything.
pub fn ordered<I, O, N, F, C>(threads: usize, mut next: N, work: F, mut consume: C) -> Result<()>
where
    I: Send,
    O: Send,
    N: FnMut() -> Result<Option<I>>,
    F: Fn(I) -> Result<O> + Sync,
    C: FnMut(O) -> Result<()>,
{
    if threads <= 1 {
        while let Some(job) = next()? {
            consume(work(job)?)?;
        }
        return Ok(());
    }
    let window = threads * 3;
    let (job_tx, job_rx) = channel::<(usize, I)>();
    let (done_tx, done_rx) = channel::<(usize, Result<O>)>();
    let job_rx = Mutex::new(job_rx);
    std::thread::scope(|scope| -> Result<()> {
        // Dropped when this returns, early or not, so the workers stop.
        let job_tx = job_tx;
        for _ in 0..threads {
            let job_rx: &Mutex<Receiver<(usize, I)>> = &job_rx;
            let done_tx = done_tx.clone();
            let work = &work;
            scope.spawn(move || loop {
                let job = job_rx
                    .lock()
                    .map_err(|_| ())
                    .and_then(|rx| rx.recv().map_err(|_| ()));
                let Ok((index, job)) = job else { return };
                // A panic must reach the caller as an error: it waits for
                // this job, and would wait for ever.
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(job)))
                    .unwrap_or_else(|_| Err(anyhow!("a worker thread crashed")));
                if done_tx.send((index, done)).is_err() {
                    return;
                }
            });
        }
        drop(done_tx);
        let mut pending: BTreeMap<usize, Result<O>> = BTreeMap::new();
        let (mut sent, mut delivered, mut exhausted) = (0usize, 0usize, false);
        let mut deliver =
            |pending: &mut BTreeMap<usize, Result<O>>, delivered: &mut usize| -> Result<()> {
                while let Some(done) = pending.remove(&*delivered) {
                    consume(done?)?;
                    *delivered += 1;
                }
                Ok(())
            };
        loop {
            while !exhausted && sent - delivered < window {
                match next()? {
                    None => exhausted = true,
                    Some(job) => {
                        job_tx
                            .send((sent, job))
                            .map_err(|_| anyhow!("the worker threads stopped"))?;
                        sent += 1;
                    }
                }
                while let Ok((index, done)) = done_rx.try_recv() {
                    pending.insert(index, done);
                }
                deliver(&mut pending, &mut delivered)?;
            }
            if exhausted && delivered == sent {
                return Ok(());
            }
            let (index, done) = done_rx
                .recv()
                .map_err(|_| anyhow!("the worker threads stopped"))?;
            pending.insert(index, done);
            deliver(&mut pending, &mut delivered)?;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_in_order_and_errors_stop_it() {
        for threads in [1, 2, 8] {
            let mut n = 0;
            let mut seen = Vec::new();
            ordered(
                threads,
                || {
                    n += 1;
                    Ok((n <= 100).then_some(n))
                },
                |i: u32| {
                    std::thread::sleep(std::time::Duration::from_micros(u64::from(i % 7) * 50));
                    Ok(i * 2)
                },
                |o| {
                    seen.push(o);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen, (1..=100).map(|i| i * 2).collect::<Vec<_>>());

            let mut n = 0;
            let mut seen = Vec::new();
            let err = ordered(
                threads,
                || {
                    n += 1;
                    Ok((n <= 100).then_some(n))
                },
                |i: u32| {
                    if i == 40 || i == 60 {
                        anyhow::bail!("job {i} failed")
                    }
                    Ok(i)
                },
                |o| {
                    seen.push(o);
                    Ok(())
                },
            )
            .unwrap_err();
            assert_eq!(err.to_string(), "job 40 failed");
            assert_eq!(seen, (1..40).collect::<Vec<_>>());
        }
    }
}
