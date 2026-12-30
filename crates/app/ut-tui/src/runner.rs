//! Running a saved workflow in a pane, one step after the other.
//!
//! Each step is typed into the shell and goes through the same check as a
//! typed command, so a risky step stops and asks. The next step starts when
//! the shell reports how the last one ended, which needs the shell's marks
//! (`ut-shell`); without them the app can't know, and says so.

use std::time::Instant;
use ut_plugin_workflow::{OnFailure, StepOutcome, StepResult, Workflow};

pub struct Runner {
    pub workflow: Workflow,
    pub pane: u64,
    pub outcomes: Vec<StepOutcome>,
    attempt: u32,
    started: Option<Instant>,
    interrupted: bool,
    /// The end was announced already.
    pub reported: bool,
}

/// What the app should do for the workflow next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Type and submit this command.
    Submit(String),
    /// The running step took too long: interrupt it (Ctrl+C).
    Interrupt,
    Wait,
    Finished { ok: bool },
}

impl Runner {
    pub fn new(workflow: Workflow, pane: u64) -> Self {
        Runner { workflow, pane, outcomes: Vec::new(), attempt: 0, started: None, interrupted: false, reported: false }
    }

    /// A step was submitted and hasn't ended.
    pub fn is_running(&self) -> bool {
        self.started.is_some()
    }

    /// The step being worked on, from 0.
    pub fn step(&self) -> usize {
        self.outcomes.len()
    }

    pub fn is_finished(&self) -> bool {
        self.step() >= self.workflow.steps.len()
    }

    pub fn succeeded(&self) -> bool {
        self.is_finished() && self.outcomes.iter().all(|o| !o.skipped && o.result.succeeded())
    }

    /// Called often; gives the next thing to do.
    pub fn poll(&mut self, now: Instant) -> Next {
        let Some(step) = self.workflow.steps.get(self.step()) else { return Next::Finished { ok: self.succeeded() } };
        match self.started {
            None => {
                self.started = Some(now);
                self.attempt += 1;
                self.interrupted = false;
                Next::Submit(self.workflow.resolve(&step.command))
            }
            Some(at) if !self.interrupted && step.timeout.is_some_and(|t| now.duration_since(at) > t) => {
                self.interrupted = true;
                Next::Interrupt
            }
            Some(_) => Next::Wait,
        }
    }

    /// The command in this workflow's pane ended.
    pub fn command_ended(&mut self, exit_code: i32) {
        if self.started.take().is_none() {
            return;
        }
        let Some(step) = self.workflow.steps.get(self.step()) else { return };
        let result = StepResult { exit_code, timed_out: self.interrupted };
        if !result.succeeded() && self.attempt < step.max_attempts {
            return; // poll() starts the next attempt
        }
        let stop = !result.succeeded() && step.on_failure == OnFailure::Stop;
        self.outcomes.push(StepOutcome { step_name: step.name.clone(), attempts: self.attempt, result, skipped: false });
        self.attempt = 0;
        if stop {
            self.stop();
        }
    }

    /// Skip everything that's left.
    pub fn stop(&mut self) {
        while let Some(step) = self.workflow.steps.get(self.outcomes.len()) {
            self.outcomes.push(StepOutcome { step_name: step.name.clone(), attempts: self.attempt, result: StepResult { exit_code: -1, timed_out: false }, skipped: true });
            self.attempt = 0;
        }
        self.started = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use ut_plugin_workflow::Step;

    #[test]
    fn steps_follow_each_other() {
        let w = Workflow::new("w").with_variable("X", "1").with_step(Step::new("a", "echo {{X}}")).with_step(Step::new("b", "true"));
        let mut r = Runner::new(w, 1);
        let t = Instant::now();
        assert_eq!(r.poll(t), Next::Submit("echo 1".into()));
        assert_eq!(r.poll(t), Next::Wait);
        r.command_ended(0);
        assert_eq!(r.poll(t), Next::Submit("true".into()));
        r.command_ended(0);
        assert_eq!(r.poll(t), Next::Finished { ok: true });
    }

    #[test]
    fn a_failed_step_retries_then_stops_the_rest() {
        let w = Workflow::new("w").with_step(Step::new("a", "x").with_retry(2)).with_step(Step::new("b", "y"));
        let mut r = Runner::new(w, 1);
        let t = Instant::now();
        for _ in 0..2 {
            assert_eq!(r.poll(t), Next::Submit("x".into()));
            r.command_ended(1);
        }
        assert_eq!(r.poll(t), Next::Finished { ok: false });
        assert_eq!(r.outcomes[0].attempts, 2);
        assert!(r.outcomes[1].skipped);
    }

    #[test]
    fn a_step_that_takes_too_long_is_interrupted_once() {
        let w = Workflow::new("w").with_step(Step::new("a", "sleep 9").with_timeout(Duration::from_secs(1)).continue_on_failure());
        let mut r = Runner::new(w, 1);
        let t = Instant::now();
        r.poll(t);
        assert_eq!(r.poll(t + Duration::from_secs(2)), Next::Interrupt);
        assert_eq!(r.poll(t + Duration::from_secs(3)), Next::Wait);
        r.command_ended(130);
        assert!(r.outcomes[0].result.timed_out);
    }
}
