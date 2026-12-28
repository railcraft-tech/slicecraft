//! What a long operation hears from its caller, and tells it: whether to
//! stop, by when, and how far it is.
//!
//! The use cases take a [`Task`] and ask [`Task::check`] between pieces of
//! work (a batch of layers, a wait for the slicer), so a cancelled MCP call
//! or a script past its time limit ends within a moment instead of running
//! on with every core.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};

/// Something a running operation says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress<'a> {
    /// A stage starts or ends.
    Stage(&'a str),
    /// `done` of `total` layers are through `what`.
    Layers {
        what: &'a str,
        done: u32,
        total: u32,
    },
}

impl std::fmt::Display for Progress<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stage(line) => f.write_str(line),
            Self::Layers { what, done, total } => write!(f, "{what} {done}/{total}"),
        }
    }
}

/// Hears progress, from any thread.
pub type Listener = Arc<dyn Fn(Progress<'_>) + Send + Sync>;

/// Says whether the caller gave up.
pub type Cancelled = Arc<dyn Fn() -> bool + Send + Sync>;

/// One caller's hold on the work done for it. The default never stops and
/// reports to nobody.
#[derive(Clone, Default)]
pub struct Task {
    cancelled: Option<Cancelled>,
    deadline: Option<Instant>,
    listener: Option<Listener>,
}

impl Task {
    /// Never stops, reports to nobody.
    pub const FREE: Self = Self {
        cancelled: None,
        deadline: None,
        listener: None,
    };

    /// The same, stopping once `cancelled` says so.
    #[must_use]
    pub fn cancelled_by(mut self, cancelled: Cancelled) -> Self {
        self.cancelled = Some(cancelled);
        self
    }

    /// The same, stopping `limit` from now, or at an earlier limit it has.
    #[must_use]
    pub fn within(mut self, limit: Duration) -> Self {
        let new = Instant::now().checked_add(limit);
        self.deadline = match (self.deadline, new) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self
    }

    /// The same, telling `listener` how far it is.
    #[must_use]
    pub fn heard_by(mut self, listener: Listener) -> Self {
        self.listener = Some(listener);
        self
    }

    /// Why to stop now, if there is a reason.
    pub fn stopped(&self) -> Option<&'static str> {
        if self.cancelled.as_ref().is_some_and(|c| c()) {
            Some("the caller cancelled it")
        } else if self.deadline.is_some_and(|d| Instant::now() > d) {
            Some("the time limit passed")
        } else {
            None
        }
    }

    /// An error once the work should stop.
    pub fn check(&self) -> Result<()> {
        if let Some(why) = self.stopped() {
            bail!("stopped: {why}");
        }
        Ok(())
    }

    /// Say that a stage starts or ends.
    pub fn stage(&self, line: &str) {
        if let Some(listener) = &self.listener {
            listener(Progress::Stage(line));
        }
    }

    /// Say that `done` of `total` layers are through `what`.
    pub fn layers(&self, what: &str, done: u32, total: u32) {
        if let Some(listener) = &self.listener {
            listener(Progress::Layers { what, done, total });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_task_stops_when_cancelled_or_late_and_keeps_the_earlier_limit() {
        assert!(Task::FREE.check().is_ok());
        let flag = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&flag);
        let t = Task::default().cancelled_by(Arc::new(move || seen.load(Ordering::Relaxed)));
        assert!(t.check().is_ok());
        flag.store(true, Ordering::Relaxed);
        assert_eq!(
            t.check().unwrap_err().to_string(),
            "stopped: the caller cancelled it"
        );
        let late = Task::default()
            .within(Duration::ZERO)
            .within(Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(late.stopped(), Some("the time limit passed"));
    }

    #[test]
    fn progress_reads_as_a_line() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let to = Arc::clone(&heard);
        let t = Task::default().heard_by(Arc::new(move |p| to.lock().unwrap().push(p.to_string())));
        t.stage("placing supports");
        t.layers("slicing layer", 25, 100);
        assert_eq!(
            *heard.lock().unwrap(),
            ["placing supports", "slicing layer 25/100"]
        );
    }
}
