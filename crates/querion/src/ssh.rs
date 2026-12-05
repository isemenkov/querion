//! What ssh needs beside the tunnels and Docker over ssh: its questions
//! relayed to the minibuffer through Querion's askpass, its stderr read
//! for the reason a connection fails, and the `Host` names of the user's
//! config for the connection form.

pub(crate) mod config;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{ChildStderr, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;

use log::{debug, warn};
use querion_editor::Answer;
use rustix::process::Uid;

use crate::askpass::{self, Server};

pub(crate) type Ask = Arc<dyn Fn(String) -> Receiver<Option<Answer>> + Send + Sync>;

/// Where ssh's questions go: Querion's own binary as `SSH_ASKPASS`, a
/// socket per attempt in `sockets`, answered by `ask`.
#[derive(Clone)]
pub(crate) struct Asker {
    pub(crate) program: PathBuf,
    pub(crate) sockets: PathBuf,
    pub(crate) uid: Uid,
    pub(crate) ask: Ask,
}

/// Logs ssh's stderr and keeps its last line, the reason a connection
/// that fails gives.
pub(crate) fn read_stderr(
    stderr: ChildStderr,
) -> (Arc<Mutex<String>>, Option<thread::JoinHandle<()>>) {
    let last_line = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&last_line);
    let thread = thread::Builder::new()
        .name("querion-ssh-stderr".to_owned())
        .spawn(move || {
            for line in BufReader::new(stderr).split(b'\n') {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                if !line.is_empty() {
                    debug!("ssh: {line}");
                    if let Ok(mut last) = kept.lock() {
                        *last = line;
                    }
                }
            }
        })
        .ok();
    (last_line, thread)
}

/// What an ssh that ended before it connected says, from its last line
/// on stderr.
pub(crate) fn ssh_failure(host: &str, line: &str) -> String {
    if line.contains("ssh_askpass") || line.contains("read_passphrase") {
        format!("cannot connect to {host}: ssh cannot ask here; it needs OpenSSH 8.4 or newer")
    } else if line.is_empty() {
        format!("cannot connect to {host}: ssh exited")
    } else {
        format!("cannot connect to {host}: {line}")
    }
}

/// Points ssh's askpass at a new socket answered by `asker`; none when
/// the socket cannot be made.
pub(crate) fn ask_through(asker: &Asker, command: &mut Command) -> Option<Server> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = asker
        .sockets
        .join(format!("askpass-ssh-{}-{n}", std::process::id()));
    let ask = Arc::clone(&asker.ask);
    match Server::start(path, asker.uid, move |prompt| ask(prompt)) {
        Ok(server) => {
            command
                .env("SSH_ASKPASS", &asker.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(askpass::SOCKET_ENV, server.path());
            Some(server)
        }
        Err(err) => {
            warn!("no askpass socket, ssh cannot ask: {err}");
            None
        }
    }
}
