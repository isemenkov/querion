//! What a run is answered, whatever its engine.

use std::time::{Duration, Instant};

use querion_db_protocol::{Error, FromHelper, Of, ReadBack, RunId};

use crate::session::{Idle, Mail, Mailbox, idle_deadline};

/// What a session does after a run.
pub(crate) enum After {
    Next,
    Take(Mail),
    Close,
}

/// The message that ends a run, none when its session closes, and what
/// is next.
pub(crate) type Ended = (Option<FromHelper>, After);

pub(crate) enum Wait {
    More,
    Ended(Box<Ended>),
}

/// The answers of one run.
pub(crate) struct Answers<'a> {
    pub(crate) mailbox: &'a Mailbox,
    pub(crate) run: RunId,
    spent: Duration,
}

impl<'a> Answers<'a> {
    pub(crate) const fn new(mailbox: &'a Mailbox, run: RunId) -> Self {
        Self {
            mailbox,
            run,
            spent: Duration::ZERO,
        }
    }

    /// `None` when the run was cancelled before.
    pub(crate) fn timed<R>(&mut self, work: impl FnOnce() -> R) -> Option<R> {
        let started = Instant::now();
        let result = self.mailbox.canceller().busy(self.run, work);
        self.spent += started.elapsed();
        result
    }

    /// Waits until the next page is asked for or the result is closed.
    pub(crate) fn wait(&self) -> Wait {
        let until = idle_deadline();
        loop {
            match self.mailbox.next_until(until) {
                Ok(Some(mail)) => {
                    if let Some(wait) = self.take(mail) {
                        return wait;
                    }
                }
                Ok(None) => return Wait::Ended(Box::new((None, After::Close))),
                Err(Idle) => return Wait::Ended(Box::new(self.idle())),
            }
        }
    }

    /// What `mail` means for a run that waits, `None` for nothing.
    pub(crate) fn take(&self, mail: Mail) -> Option<Wait> {
        let ended = match mail {
            Mail::More(run) if run == self.run => return Some(Wait::More),
            Mail::Cancel(run) if run == self.run => self.cancelled(),
            Mail::CloseRun(run) if run == self.run => {
                self.closed("the result was closed", After::Next)
            }
            mail @ (Mail::Execute { .. }
            | Mail::Schema { .. }
            | Mail::Export { .. }
            | Mail::Apply { .. }
            | Mail::Commit(_)) => self.closed(
                "the result was closed by a later statement",
                After::Take(mail),
            ),
            Mail::Lose(reason) => {
                let closed = format!("the result was closed: {reason}");
                self.closed(&closed, After::Take(Mail::Lose(reason)))
            }
            _ => return None,
        };
        Some(Wait::Ended(Box::new(ended)))
    }

    /// No page was asked for in time.
    pub(crate) fn idle(&self) -> Ended {
        self.closed("the result was closed after 5 minutes", After::Next)
    }

    fn closed(&self, reason: &str, after: After) -> Ended {
        let message = FromHelper::RunClosed {
            run: self.run,
            reason: reason.to_owned(),
        };
        (Some(message), after)
    }

    pub(crate) const fn cancelled(&self) -> Ended {
        (Some(FromHelper::Cancelled { run: self.run }), After::Next)
    }

    pub(crate) const fn failed(&self, error: Error) -> Ended {
        let of = Of::Run(self.run);
        (Some(FromHelper::Failed { of, error }), After::Next)
    }

    /// The export's file is in its place.
    pub(crate) fn exported(&self, (rows, bytes): (u64, u64)) -> Ended {
        let message = FromHelper::Exported {
            run: self.run,
            rows,
            bytes,
            elapsed_us: u64::try_from(self.spent.as_micros()).unwrap_or(u64::MAX),
        };
        (Some(message), After::Next)
    }

    /// Every change was applied.
    pub(crate) fn applied(&self, rows: Vec<ReadBack>) -> Ended {
        let message = FromHelper::Applied {
            run: self.run,
            rows,
        };
        (Some(message), After::Next)
    }

    /// No change was applied, as `change` or what was around them failed.
    pub(crate) const fn not_applied(&self, change: Option<u32>, error: Error) -> Ended {
        let message = FromHelper::NotApplied {
            run: self.run,
            change,
            error,
        };
        (Some(message), After::Next)
    }

    pub(crate) fn done(&self, affected: Option<u64>) -> Ended {
        let message = FromHelper::Done {
            run: self.run,
            affected,
            elapsed_us: u64::try_from(self.spent.as_micros()).unwrap_or(u64::MAX),
        };
        (Some(message), After::Next)
    }
}
