//! The job the updater runs and the progress it reports.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// Output lines kept per job (the oldest are dropped).
const MAX_LINES: usize = 200;
/// Longest kept line (progress bars of `docker pull` can be very long).
const MAX_LINE_CHARS: usize = 240;

/// Where a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Succeeded,
    Failed,
}

/// One update run, as reported by `/v1/job`.
#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: u64,
    /// Version being installed, without a leading `v`.
    pub version: String,
    pub state: State,
    /// The current (or last) step: `check`, `download`, `pull`, `apply`, `done`.
    pub step: String,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    /// Why it failed, or a closing note.
    pub message: String,
    /// Output of the steps, newest last.
    pub lines: Vec<String>,
}

/// The shared slot holding the current or last job, plus the redaction list.
#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    job: Option<Job>,
    next_id: u64,
    secrets: Vec<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start a job unless one is running. `None` = busy.
    pub fn begin(&self, version: &str) -> Option<Job> {
        let mut inner = self.lock();
        if inner
            .job
            .as_ref()
            .is_some_and(|j| j.state == State::Running)
        {
            return None;
        }
        inner.next_id += 1;
        let job = Job {
            id: inner.next_id,
            version: version.to_owned(),
            state: State::Running,
            step: "check".to_owned(),
            started_ms: now_ms(),
            finished_ms: None,
            message: String::new(),
            lines: Vec::new(),
        };
        inner.job = Some(job.clone());
        Some(job)
    }

    /// The current or last job.
    pub fn snapshot(&self) -> Option<Job> {
        self.lock().job.clone()
    }

    /// Set the values that must never appear in the output.
    pub fn set_secrets(&self, secrets: Vec<String>) {
        self.lock().secrets = secrets;
    }

    /// Enter a step.
    pub fn step(&self, name: &str) {
        if let Some(job) = self.lock().job.as_mut() {
            name.clone_into(&mut job.step);
        }
    }

    /// Append an output line (redacted, cut, empty lines dropped).
    pub fn line(&self, text: &str) {
        let mut inner = self.lock();
        let mut line = text.trim().to_owned();
        if line.is_empty() {
            return;
        }
        for secret in &inner.secrets {
            line = line.replace(secret.as_str(), "***");
        }
        let line: String = line.chars().take(MAX_LINE_CHARS).collect();
        if let Some(job) = inner.job.as_mut() {
            job.lines.push(line);
            if job.lines.len() > MAX_LINES {
                let excess = job.lines.len() - MAX_LINES;
                job.lines.drain(..excess);
            }
        }
    }

    /// End the job.
    pub fn finish(&self, outcome: Result<(), String>) {
        let mut inner = self.lock();
        if let Some(job) = inner.job.as_mut() {
            job.finished_ms = Some(now_ms());
            match outcome {
                Ok(()) => {
                    job.state = State::Succeeded;
                    "done".clone_into(&mut job.step);
                    "the stack runs the new version".clone_into(&mut job.message);
                }
                Err(message) => {
                    job.state = State::Failed;
                    job.message = message;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_job_at_a_time_and_lines_are_redacted_and_bounded() {
        let slot = Slot::default();
        slot.set_secrets(vec!["hunter2hunter2".to_owned()]);
        assert!(slot.begin("1.0.0").is_some());
        assert!(slot.begin("1.0.1").is_none());
        slot.line("  pulling with hunter2hunter2 now  ");
        slot.line("   ");
        for i in 0..(MAX_LINES + 20) {
            slot.line(&format!("line {i}"));
        }
        slot.line(&"x".repeat(1000));
        let job = slot.snapshot().expect("job");
        assert_eq!(job.lines.len(), MAX_LINES);
        assert!(job.lines.iter().all(|l| !l.contains("hunter2")));
        assert_eq!(
            job.lines.last().map(|l| l.chars().count()),
            Some(MAX_LINE_CHARS)
        );
        slot.finish(Err("boom".into()));
        let job = slot.snapshot().expect("job");
        assert_eq!(job.state, State::Failed);
        assert!(job.finished_ms.is_some());
        // A finished job makes room for the next one, with a new id.
        let next = slot.begin("1.0.1").expect("free");
        assert_eq!(next.id, 2);
    }
}
