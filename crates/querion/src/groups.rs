//! The process groups of the children Querion starts, killed on quit
//! and from the panic hook.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use log::debug;
use rustix::process::{Pid, Signal, kill_process_group};

/// The process groups of the running children.
#[derive(Debug, Clone, Default)]
pub(crate) struct Groups(Arc<Mutex<BTreeSet<i32>>>);

impl Groups {
    pub(crate) fn add(&self, pid: i32) {
        if let Ok(mut groups) = self.0.lock() {
            groups.insert(pid);
        }
    }

    pub(crate) fn remove(&self, pid: i32) {
        if let Ok(mut groups) = self.0.lock() {
            groups.remove(&pid);
        }
    }

    /// `SIGKILL` to every group.
    pub(crate) fn kill_all(&self) {
        if let Ok(groups) = self.0.lock() {
            groups.iter().copied().for_each(kill);
        }
    }

    /// As `kill_all`, but nothing when another thread holds the list, as
    /// a panic hook must not block.
    pub(crate) fn try_kill_all(&self) {
        if let Ok(groups) = self.0.try_lock() {
            groups.iter().copied().for_each(kill);
        }
    }

    #[cfg(test)]
    pub(crate) fn pids(&self) -> Vec<i32> {
        self.0
            .lock()
            .map_or_default(|groups| groups.iter().copied().collect())
    }
}

/// `SIGKILL` to the process group of `pid`.
pub(crate) fn kill(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid)
        && let Err(err) = kill_process_group(pid, Signal::KILL)
        && err.kind() != io::ErrorKind::NotFound
    {
        debug!("cannot kill process group {pid}: {err}");
    }
}
