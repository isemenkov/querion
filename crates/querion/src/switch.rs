//! A switch of this Querion to another project, from the pick to the
//! moment it can happen: no save or commit running, nothing modified,
//! and the new project's socket claimed.

use std::path::{Path, PathBuf};

use crate::disk::QuitStep;

/// The project picked and the one whose socket is being claimed.
#[derive(Debug, Default)]
pub(crate) struct Switch {
    wanted: Option<PathBuf>,
    claiming: Option<PathBuf>,
    /// How many switches happened.
    epoch: u64,
}

/// What a waiting switch does next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Wait,
    /// Ask the token, then claim the project's socket.
    Claim(PathBuf),
    /// The message: documents are modified.
    Cancel(String),
}

/// What an answered claim does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claimed {
    /// Not wanted any more, or to be claimed again once saves are done.
    Drop,
    /// A Querion running there took the window: this one quits.
    Quit,
    Switch,
    /// The message: documents were modified meanwhile.
    Cancel(String),
}

fn not_switched(names: &str) -> String {
    format!("not switched: {names} not saved")
}

impl Switch {
    /// Raised by each switch; work asked before one is dropped.
    pub(crate) const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) const fn switched(&mut self) {
        self.epoch += 1;
    }

    /// Whether a project picked waits to be switched to.
    pub(crate) const fn waits(&self) -> bool {
        self.wanted.is_some()
    }

    /// A later pick replaces a waiting one.
    pub(crate) fn pick(&mut self, root: PathBuf) {
        self.wanted = Some(root);
    }

    /// This project was picked, or a quit asked: nothing switches.
    pub(crate) fn stay(&mut self) {
        self.wanted = None;
        self.claiming = None;
    }

    /// Once `step` says no save runs and nothing is modified, and
    /// nothing `busy` (a start, a commit) runs, the picked project is
    /// claimed.
    pub(crate) fn settle(&mut self, step: QuitStep, busy: bool) -> Next {
        if self.wanted.is_none() || self.claiming.is_some() || busy {
            return Next::Wait;
        }
        match step {
            QuitStep::Wait => Next::Wait,
            QuitStep::Exit => self.wanted.take().map_or(Next::Wait, Next::Claim),
            QuitStep::Cancel(names) => {
                self.wanted = None;
                Next::Cancel(not_switched(&names))
            }
        }
    }

    pub(crate) fn claiming(&mut self, root: PathBuf) {
        self.claiming = Some(root);
    }

    /// The claim of `root` could not be made; whether it was still the
    /// one wanted.
    pub(crate) fn failed(&mut self, root: &Path) -> bool {
        self.claiming.take_if(|claiming| claiming == root).is_some()
    }

    /// The claim of `root` answered, `joined` when another Querion took
    /// the window; `step` and `busy` as for `settle`, as they are now.
    pub(crate) fn claimed(
        &mut self,
        root: &Path,
        joined: bool,
        step: QuitStep,
        busy: bool,
    ) -> Claimed {
        if self.claiming.take_if(|claiming| claiming == root).is_none() {
            return Claimed::Drop;
        }
        if joined {
            self.wanted = None;
            return Claimed::Quit;
        }
        if self.wanted.is_some() {
            return Claimed::Drop;
        }
        match step {
            QuitStep::Exit if !busy => Claimed::Switch,
            QuitStep::Exit | QuitStep::Wait => {
                self.wanted = Some(root.to_path_buf());
                Claimed::Drop
            }
            QuitStep::Cancel(names) => Claimed::Cancel(not_switched(&names)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        PathBuf::from(format!("/{name}"))
    }

    fn claimed_switch(name: &str) -> Switch {
        let mut switch = Switch::default();
        switch.pick(root(name));
        assert_eq!(
            switch.settle(QuitStep::Exit, false),
            Next::Claim(root(name))
        );
        switch.claiming(root(name));
        switch
    }

    #[test]
    fn nothing_picked_waits() {
        let mut switch = Switch::default();
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
    }

    #[test]
    fn a_modified_document_cancels_with_its_name() {
        let mut switch = Switch::default();
        switch.pick(root("q"));
        assert_eq!(
            switch.settle(QuitStep::Cancel("a.txt and 1 more".to_owned()), false),
            Next::Cancel("not switched: a.txt and 1 more not saved".to_owned())
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
    }

    #[test]
    fn a_running_save_or_commit_is_waited_for() {
        let mut switch = Switch::default();
        switch.pick(root("q"));
        assert_eq!(switch.settle(QuitStep::Wait, false), Next::Wait);
        assert_eq!(switch.settle(QuitStep::Exit, true), Next::Wait);
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Claim(root("q")));
    }

    #[test]
    fn a_later_pick_replaces_the_waiting_one() {
        let mut switch = Switch::default();
        switch.pick(root("q"));
        switch.pick(root("r"));
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Claim(root("r")));
    }

    #[test]
    fn an_owned_claim_switches() {
        let mut switch = claimed_switch("q");
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
        assert_eq!(
            switch.claimed(&root("q"), false, QuitStep::Exit, false),
            Claimed::Switch
        );
        assert_eq!(
            switch.claimed(&root("q"), false, QuitStep::Exit, false),
            Claimed::Drop
        );
    }

    #[test]
    fn a_joined_claim_quits() {
        let mut switch = claimed_switch("q");
        switch.pick(root("r"));
        assert_eq!(
            switch.claimed(&root("q"), true, QuitStep::Exit, false),
            Claimed::Quit
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
    }

    #[test]
    fn a_pick_while_claiming_drops_the_claim_and_goes_on() {
        let mut switch = claimed_switch("q");
        switch.pick(root("r"));
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
        assert_eq!(
            switch.claimed(&root("q"), false, QuitStep::Exit, false),
            Claimed::Drop
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Claim(root("r")));
    }

    #[test]
    fn staying_drops_a_claim_in_flight() {
        let mut switch = claimed_switch("q");
        switch.stay();
        assert_eq!(
            switch.claimed(&root("q"), false, QuitStep::Exit, false),
            Claimed::Drop
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
    }

    #[test]
    fn work_started_while_claiming_claims_again_or_cancels() {
        let mut switch = claimed_switch("q");
        assert_eq!(
            switch.claimed(&root("q"), false, QuitStep::Wait, false),
            Claimed::Drop
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Claim(root("q")));
        switch.claiming(root("q"));
        assert_eq!(
            switch.claimed(
                &root("q"),
                false,
                QuitStep::Cancel("a.txt".to_owned()),
                false
            ),
            Claimed::Cancel("not switched: a.txt not saved".to_owned())
        );
        assert_eq!(switch.settle(QuitStep::Exit, false), Next::Wait);
    }

    #[test]
    fn a_failed_claim_counts_only_when_wanted() {
        let mut switch = claimed_switch("q");
        assert!(!switch.failed(&root("r")));
        assert!(switch.failed(&root("q")));
        assert!(!switch.failed(&root("q")));
    }
}
