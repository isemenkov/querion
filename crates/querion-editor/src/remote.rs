//! A Querion whose files are on an ssh host: what it shows of the
//! connection, the commands that start and restart one, and the
//! commands that need what the connection does not offer yet.

use std::collections::VecDeque;
use std::path::PathBuf;

use querion_remote::Target;

use crate::database::ConnectionField;
use crate::editor::Editor;
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;

/// The picker history list the targets typed in `ssh_connect` go to.
const HISTORY: &str = "ssh";
const SCHEME: &str = "ssh://";

/// Where the connection of a remote Querion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    Down,
}

/// The `Host` names of the ssh config, for the prompt that asked last.
#[derive(Debug, Clone, Default)]
pub(crate) struct SshHosts {
    /// The number of the last read asked for.
    seq: u64,
    hosts: Vec<String>,
}

/// The host a remote Querion works on and its connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    /// `ssh://[user@]host[:port]`, what its recent projects are keyed by.
    pub authority: String,
    pub status: RemoteStatus,
    /// Why there is no connection, or why the target could not be opened,
    /// kept until connected.
    pub error: Option<String>,
    /// Whether the target's working directory and project are known.
    pub placed: bool,
    /// The host's home directory, once the session says it.
    pub home: Option<PathBuf>,
}

impl Editor {
    /// Makes this a Querion of `target`'s files, connecting.
    pub fn set_remote(&mut self, target: Option<&Target>) {
        self.remote = target.map(|target| Remote {
            host: target.host.clone(),
            authority: target.authority(),
            status: RemoteStatus::Connecting,
            error: None,
            placed: false,
            home: None,
        });
    }

    /// The host's home directory, which is no project.
    pub fn set_remote_home(&mut self, home: Option<PathBuf>) {
        if let Some(remote) = &mut self.remote {
            remote.home = home;
        }
    }

    #[must_use]
    pub const fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }

    pub fn set_remote_status(&mut self, status: RemoteStatus) {
        if let Some(remote) = &mut self.remote {
            remote.status = status;
            if status == RemoteStatus::Connected {
                remote.error = None;
            }
        }
    }

    /// Why the connection failed or broke, or the target did not open.
    pub fn set_remote_error(&mut self, error: String) {
        if let Some(remote) = &mut self.remote {
            remote.error = Some(error);
        }
    }

    /// The target's directories are set: its project can be shown, and
    /// what waited for them is listed.
    pub fn set_remote_placed(&mut self) {
        if let Some(remote) = &mut self.remote {
            remote.placed = true;
        }
        self.in_every_window(|editor| {
            editor.list_placed_picker();
            editor.list_placed_explorer();
        });
    }

    /// The target's directories will not be known: what waits for them
    /// ends with `message`.
    pub fn remote_place_failed(&mut self, message: &str) {
        self.in_every_window(|editor| {
            editor.fail_placed_picker(message);
            editor.fail_placed_explorer(message);
        });
    }

    /// What stands for a remote Querion's project until it is known, and
    /// whether it is why it cannot be: connecting, or the failure and
    /// the command that tries again.
    #[must_use]
    pub fn connection_line(&self) -> Option<(String, bool)> {
        let remote = self.remote.as_ref().filter(|remote| !remote.placed)?;
        Some(match (remote.status, &remote.error) {
            (RemoteStatus::Connected, Some(error)) => (error.clone(), true),
            (RemoteStatus::Connected, None) | (RemoteStatus::Connecting, _) => {
                (format!("connecting to {}…", remote.host), false)
            }
            (RemoteStatus::Down, error) => {
                let error = error
                    .clone()
                    .unwrap_or_else(|| format!("{} disconnected", remote.host));
                (format!("{error}; :ssh_reconnect tries again"), true)
            }
        })
    }

    /// Why a remote Querion does not run the command `name`.
    pub(crate) fn refused_remotely(&self, name: &str) -> Option<&'static str> {
        self.remote.as_ref()?;
        if name.starts_with("git_") {
            Some("git is not available over ssh")
        } else if matches!(name, "grep" | "global_search") {
            Some("project search is not available over ssh")
        } else if name.starts_with("format") {
            Some("formatting is not available over ssh")
        } else if name == "database_open" {
            Some("sqlite files are not available over ssh")
        } else {
            None
        }
    }

    /// `ssh_connect`: asks for the target, `ssh://` typed already,
    /// and reads the config's hosts for `tab`.
    pub(crate) fn ssh_connect_prompt(&mut self) {
        let mut prompt = Prompt::new(PromptKind::SshTarget, "connect to: ");
        prompt.insert(SCHEME);
        self.open_prompt(prompt);
        self.read_ssh_hosts();
    }

    /// Asks for the config's hosts, for `tab` in the prompt just opened.
    pub(crate) fn read_ssh_hosts(&mut self) {
        self.ssh_hosts.seq += 1;
        self.ssh_hosts.hosts.clear();
        self.requests.push(Request::SshHosts {
            seq: self.ssh_hosts.seq,
        });
    }

    /// Whether the prompt open is one whose host `tab` completes: the
    /// target prompt or the connection form's `ssh`.
    fn ssh_host_prompt(&self) -> bool {
        self.window.prompt.as_ref().is_some_and(|prompt| {
            matches!(
                prompt.kind(),
                PromptKind::SshTarget | PromptKind::FormField(ConnectionField::Ssh)
            )
        })
    }

    /// The config's hosts read for the read `seq`: kept while the prompt
    /// that asked is open, dropped when a newer one asked or it closed.
    pub fn set_ssh_hosts(&mut self, seq: u64, hosts: Vec<String>) {
        if seq == self.ssh_hosts.seq && self.ssh_host_prompt() {
            self.ssh_hosts.hosts = hosts;
        }
    }

    /// `tab` (`S-tab` when `back`) in the target prompt or the form's
    /// `ssh`: the host completed, nothing past it.
    pub(crate) fn complete_ssh_host(&mut self, back: bool) {
        let hosts = self.ssh_host_candidates();
        if let Some(prompt) = &mut self.window.prompt {
            let at = match prompt.kind() {
                PromptKind::SshTarget => host_start(prompt.input()),
                _ => field_host_start(prompt.input()),
            };
            if let Some(at) = at {
                prompt.complete_after(at, hosts.iter().map(String::as_str), back);
            }
        }
    }

    /// What `tab` completes the host with: the config's hosts, those of
    /// the recent remote projects shown and those typed before; no IPv6
    /// address, which would need brackets.
    pub(crate) fn ssh_host_candidates(&self) -> Vec<String> {
        let typed = self
            .pickers
            .history
            .get(HISTORY)
            .into_iter()
            .flatten()
            .map(String::as_str);
        let recent: Vec<String> = self
            .shown_projects()
            .into_iter()
            .filter_map(|at| at.target)
            .collect();
        let mut hosts = self.ssh_hosts.hosts.clone();
        hosts.extend(
            recent
                .iter()
                .map(String::as_str)
                .chain(typed)
                .filter_map(|text| Target::parse(text.as_bytes()).ok())
                .map(|target| target.host),
        );
        hosts.retain(|host| !host.contains(':'));
        hosts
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

    /// The target prompt's line: a Querion is started on it.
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
        self.set_message(format!("starting a Querion on {target}"));
    }

    /// `ssh_reconnect`.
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

/// Where the host starts in the target prompt's `input`: after `ssh://`
/// or the user's `@`; `None` once a `/`, `:` or `]` is typed after the
/// host, as only the host is completed.
/// Where the host starts in the form's `ssh`: as in the target prompt
/// when it starts with `ssh://`, else after the user's `@`.
fn field_host_start(input: &str) -> Option<usize> {
    if input.starts_with(SCHEME) {
        return host_start(input);
    }
    if input.contains(['/', ':', ']']) {
        return None;
    }
    Some(input.rfind('@').map_or(0, |at| at + 1))
}

fn host_start(input: &str) -> Option<usize> {
    let rest = input.strip_prefix(SCHEME)?;
    if rest.contains(['/', ':', ']']) {
        return None;
    }
    Some(SCHEME.len() + rest.rfind('@').map_or(0, |at| at + 1))
}
