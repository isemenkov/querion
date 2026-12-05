//! The `Host` names of the ssh config, which `tab` completes the
//! connection form's `ssh` with.

use crate::database::ConnectionField;
use crate::editor::Editor;
use crate::prompt::PromptKind;
use crate::request::Request;

const SCHEME: &str = "ssh://";

/// The `Host` names of the ssh config, for the prompt that asked last.
#[derive(Debug, Clone, Default)]
pub(crate) struct SshHosts {
    /// The number of the last read asked for.
    seq: u64,
    hosts: Vec<String>,
}

impl Editor {
    /// Asks for the config's hosts, for `tab` in the prompt just opened.
    pub(crate) fn read_ssh_hosts(&mut self) {
        self.ssh_hosts.seq += 1;
        self.ssh_hosts.hosts.clear();
        self.requests.push(Request::SshHosts {
            seq: self.ssh_hosts.seq,
        });
    }

    /// Whether the prompt open is the connection form's `ssh`, whose
    /// host `tab` completes.
    fn ssh_host_prompt(&self) -> bool {
        self.window.prompt.as_ref().is_some_and(|prompt| {
            matches!(prompt.kind(), PromptKind::FormField(ConnectionField::Ssh))
        })
    }

    /// The config's hosts read for the read `seq`: kept while the prompt
    /// that asked is open, dropped when a newer one asked or it closed.
    pub fn set_ssh_hosts(&mut self, seq: u64, hosts: Vec<String>) {
        if seq == self.ssh_hosts.seq && self.ssh_host_prompt() {
            self.ssh_hosts.hosts = hosts;
        }
    }

    /// `tab` (`S-tab` when `back`) in the form's `ssh`: the host
    /// completed, nothing past it.
    pub(crate) fn complete_ssh_host(&mut self, back: bool) {
        let hosts = self.ssh_host_candidates();
        if let Some(prompt) = &mut self.window.prompt
            && let Some(at) = field_host_start(prompt.input())
        {
            prompt.complete_after(at, hosts.iter().map(String::as_str), back);
        }
    }

    /// What `tab` completes the host with: the config's hosts; no IPv6
    /// address, which would need brackets.
    pub(crate) fn ssh_host_candidates(&self) -> Vec<String> {
        let mut hosts = self.ssh_hosts.hosts.clone();
        hosts.retain(|host| !host.contains(':'));
        hosts
    }
}

/// Where the host starts in the form's `ssh`: after `ssh://` and the
/// user's `@`, or after the user's `@` alone; `None` once a `/`, `:` or
/// `]` is typed after the host, as only the host is completed.
fn field_host_start(input: &str) -> Option<usize> {
    let (start, rest) = match input.strip_prefix(SCHEME) {
        Some(rest) => (SCHEME.len(), rest),
        None => (0, input),
    };
    if rest.contains(['/', ':', ']']) {
        return None;
    }
    Some(start + rest.rfind('@').map_or(0, |at| at + 1))
}
