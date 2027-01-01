//! Where the progress of a running command goes: a terminal line, or an MCP
//! client's notifications.

use std::io::IsTerminal;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slicecraft_application::task::{Progress, Task};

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

    /// Rate limit any kind of update, including stages emitted by scripts.
    pub(super) fn due(&self) -> bool {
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
}
