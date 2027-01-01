//! Where the progress of a running command goes: a terminal line, or an MCP
//! client's notifications.

use std::future::Future;
use std::io::IsTerminal;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slicecraft_application::task::{Progress, Task};
use tokio::sync::{oneshot, watch};
use tokio::time::{self, sleep_until};

/// Lets every stage through, and layer counts at most once per `every`,
/// with the last one always.
pub struct Throttle {
    every: Duration,
    last: Mutex<Option<Instant>>,
}

impl Throttle {
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            last: Mutex::new(None),
        }
    }

    pub fn passes(&self, progress: &Progress<'_>) -> bool {
        let Progress::Layers { done, total, .. } = progress else {
            return true;
        };
        self.due() || done == total
    }

    fn due(&self) -> bool {
        let Ok(mut last) = self.last.lock() else {
            return false;
        };
        let now = Instant::now();
        let due = last.is_none_or(|l| now.duration_since(l) >= self.every);
        if due {
            *last = Some(now);
        }
        due
    }
}

/// Send the latest pending update once the interval allows. Completion can
/// flush one last update immediately before the tool response.
pub(super) async fn forward_progress<F>(
    mut updates: watch::Receiver<String>,
    mut finished: oneshot::Receiver<()>,
    interval: Duration,
    mut send: impl FnMut(String) -> F,
) where
    F: Future<Output = bool>,
{
    let mut next = time::Instant::now();
    loop {
        tokio::select! {
            biased;
            update = updates.changed() => {
                if update.is_err() {
                    break;
                }
            }
            _ = &mut finished => break,
        }
        let flushing = tokio::select! {
            biased;
            _ = &mut finished => true,
            _ = sleep_until(next) => false,
        };
        let message = updates.borrow_and_update().clone();
        if !send(message).await || flushing {
            break;
        }
        next = time::Instant::now() + interval;
    }
}

/// A task for the command line: progress on stderr when it is a terminal.
pub fn terminal() -> Task {
    if !std::io::stderr().is_terminal() {
        return Task::FREE;
    }
    let throttle = Throttle::new(Duration::from_millis(100));
    Task::default().heard_by(Arc::new(move |p| {
        if !throttle.passes(&p) {
            return;
        }
        match p {
            Progress::Stage(line) => eprintln!("{line}"),
            // Workers finish in any order: the line is done with the last layer.
            Progress::Layers { done, total, .. } if done == total => eprintln!("\r{p}"),
            Progress::Layers { .. } => eprint!("\r{p}"),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[test]
    fn stages_and_the_last_layer_always_pass() {
        let t = Throttle::new(Duration::from_secs(60));
        let layer = |done| Progress::Layers {
            what: "slicing",
            done,
            total: 100,
        };
        let passed: Vec<u32> = (1..=100).filter(|&n| t.passes(&layer(n))).collect();
        assert_eq!(passed, [1, 100]);
        assert!(t.passes(&Progress::Stage("x")) && t.passes(&Progress::Stage("y")));
    }

    #[tokio::test(start_paused = true)]
    async fn sends_the_latest_update_during_a_quiet_stage_and_flushes_on_completion() {
        let (updates, receiver) = watch::channel(String::new());
        let (finish, finished) = oneshot::channel();
        let (sent, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        let interval = Duration::from_secs(1);
        let forward = tokio::spawn(async move {
            forward_progress(receiver, finished, interval, |message| {
                ready(sent.send(message).is_ok())
            })
            .await;
        });

        updates.send("reading model".into()).unwrap();
        assert_eq!(notifications.recv().await.as_deref(), Some("reading model"));
        let first = time::Instant::now();
        updates.send("checking the model".into()).unwrap();
        updates.send("placing supports".into()).unwrap();

        time::advance(Duration::from_millis(500)).await;
        assert!(notifications.try_recv().is_err());
        assert_eq!(
            notifications.recv().await.as_deref(),
            Some("placing supports")
        );
        assert!(first.elapsed() >= interval);

        let last = time::Instant::now();
        updates.send("layer 9/10".into()).unwrap();
        updates.send("layer 10/10".into()).unwrap();
        finish.send(()).unwrap();
        assert_eq!(notifications.recv().await.as_deref(), Some("layer 10/10"));
        assert!(last.elapsed() < interval);
        forward.await.unwrap();
        assert!(notifications.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn completion_without_pending_progress_does_not_repeat_the_last_message() {
        let (updates, receiver) = watch::channel(String::new());
        let (finish, finished) = oneshot::channel();
        let (sent, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        let forward = tokio::spawn(async move {
            forward_progress(receiver, finished, Duration::from_secs(1), |message| {
                ready(sent.send(message).is_ok())
            })
            .await;
        });

        updates.send("slicing".into()).unwrap();
        assert_eq!(notifications.recv().await.as_deref(), Some("slicing"));
        finish.send(()).unwrap();
        forward.await.unwrap();
        assert!(notifications.recv().await.is_none());
    }
}
