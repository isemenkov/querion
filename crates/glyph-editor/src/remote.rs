//! A Glyph whose files are on an ssh host: what it shows of the
//! connection, the commands that start and restart one, and the
//! commands that need what the connection does not offer yet.

use std::collections::VecDeque;

use crate::editor::Editor;
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;

/// The experiment remote projects are behind.
pub const EXPERIMENT: &str = "ssh";
/// The picker history list the targets typed in `exp_ssh_connect` go to.
const HISTORY: &str = "ssh";
const SCHEME: &str = "ssh://";

/// Where the connection of a remote Glyph is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    Down,
}

/// The host a remote Glyph works on and its connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    pub status: RemoteStatus,
}

impl Editor {
    /// Makes this a Glyph of `host`'s files, connecting.
    pub fn set_remote(&mut self, host: Option<String>) {
        self.remote = host.map(|host| Remote {
            host,
            status: RemoteStatus::Connecting,
        });
    }

    #[must_use]
    pub const fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }

    pub fn set_remote_status(&mut self, status: RemoteStatus) {
        if let Some(remote) = &mut self.remote {
            remote.status = status;
        }
    }

    /// Why a remote Glyph does not run the command `name`.
    pub(crate) fn refused_remotely(&self, name: &str) -> Option<&'static str> {
        self.remote.as_ref()?;
        if name.starts_with("git_") {
            Some("git is not available over ssh")
        } else if matches!(name, "grep" | "global_search") {
            Some("project search is not available over ssh")
        } else if name.starts_with("format") {
            Some("formatting is not available over ssh")
        } else {
            None
        }
    }

    /// `exp_ssh_connect`: asks for the target, `ssh://` typed already.
    pub(crate) fn ssh_connect_prompt(&mut self) {
        let mut prompt = Prompt::new(PromptKind::SshTarget, "connect to: ");
        prompt.insert(SCHEME);
        self.open_prompt(prompt);
    }

    /// The targets typed before, oldest first, while the target prompt
    /// is open.
    pub(crate) fn ssh_prompt_history(&self) -> Option<VecDeque<String>> {
        self.window
            .prompt
            .as_ref()
            .filter(|prompt| *prompt.kind() == PromptKind::SshTarget)?;
        Some(
            self.pickers
                .history
                .get(HISTORY)
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// The target prompt's line: a Glyph is started on it.
    pub(crate) fn accept_ssh_target(&mut self, line: &str) {
        let target = line.trim();
        if target.is_empty() || target == SCHEME {
            return;
        }
        if !target.starts_with(SCHEME) {
            self.set_message(format!("{target} is not an ssh:// target"));
            return;
        }
        prompt::remember(
            self.pickers.history.entry(HISTORY.to_owned()).or_default(),
            target,
        );
        self.requests.push(Request::SshConnect {
            target: target.to_owned(),
        });
        self.set_message(format!("starting a Glyph on {target}"));
    }

    /// `exp_ssh_reconnect`.
    pub(crate) fn ssh_reconnect(&mut self) {
        match &self.remote {
            None => self.set_message("not connected over ssh"),
            Some(remote) if remote.status == RemoteStatus::Connected => {
                let message = format!("connected to {}", remote.host);
                self.set_message(message);
            }
            Some(remote) => {
                let message = format!("connecting to {}…", remote.host);
                self.requests.push(Request::SshReconnect);
                self.set_message(message);
            }
        }
    }
}
