//! The way into a container when no address reaches it: a Unix socket
//! of Querion's whose every connection runs `docker exec -i` with the
//! script of `relay.sh`, which joins its stdin and stdout to the server's
//! port inside. Copies go through fixed buffers on blocking threads, so
//! a reader that stops reading stops the server's sending too.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use log::debug;

use super::docker::Runner;
use crate::groups::Groups;
use crate::groups::kill;

/// What runs inside the container.
pub(crate) const SCRIPT: &str = include_str!("relay.sh");
/// The wait after a failed accept, so an error that stays does not spin.
const ACCEPT_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);
/// The script's exit when the image has no tool for it.
const NO_TOOL: i32 = 3;
/// `docker exec`'s exits when the image has no `sh`.
const NO_SHELL: [i32; 2] = [126, 127];

/// The command words of one relay to `port` of container `id`.
pub(crate) fn words(id: &str, port: u16) -> Vec<String> {
    [
        "exec",
        "-i",
        id,
        "sh",
        "-c",
        SCRIPT,
        "querion-relay",
        &port.to_string(),
    ]
    .map(str::to_owned)
    .into()
}

/// The relay of one session's container; its processes are killed and
/// its socket removed when it is dropped.
pub(crate) struct Relay {
    path: PathBuf,
    /// The listening socket, shut down to end the accepting thread even
    /// when its path is gone.
    listener: UnixListener,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

/// What the relay's threads share.
struct Shared {
    /// The process groups of its `docker exec`s that run.
    pids: Mutex<BTreeSet<i32>>,
    /// Why the last one could not reach the server, when it is known.
    failure: Mutex<Option<String>>,
}

impl Relay {
    /// Listens at `path`, which only this user can open, for connections
    /// to `port` of container `id`, shown as `shown`.
    ///
    /// # Errors
    ///
    /// The socket or its thread cannot be made.
    pub(crate) fn start(
        path: PathBuf,
        runner: Runner,
        id: String,
        port: u16,
        shown: String,
        groups: Groups,
    ) -> io::Result<Self> {
        fs::remove_file(&path).ok();
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let own = listener.try_clone()?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            pids: Mutex::default(),
            failure: Mutex::default(),
        });
        let (stopping, serving) = (Arc::clone(&stop), Arc::clone(&shared));
        let thread = thread::Builder::new()
            .name("querion-relay".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else {
                        thread::sleep(ACCEPT_PAUSE);
                        continue;
                    };
                    let job = Job {
                        runner: runner.clone(),
                        id: id.clone(),
                        port,
                        shown: shown.clone(),
                        groups: groups.clone(),
                        shared: Arc::clone(&serving),
                    };
                    thread::Builder::new()
                        .name("querion-relay-exec".to_owned())
                        .spawn(move || job.run(&stream))
                        .ok();
                }
            })?;
        Ok(Self {
            path,
            listener: own,
            stop,
            thread: Some(thread),
            shared,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Why a connection through it found no server, when one did not.
    pub(crate) fn failure(&self) -> Option<String> {
        self.shared
            .failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        rustix::net::shutdown(&self.listener, rustix::net::Shutdown::Read).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        let pids = std::mem::take(
            &mut *self
                .shared
                .pids
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        pids.into_iter().for_each(kill);
        fs::remove_file(&self.path).ok();
    }
}

/// One connection through the relay.
struct Job {
    runner: Runner,
    id: String,
    port: u16,
    shown: String,
    groups: Groups,
    shared: Arc<Shared>,
}

impl Job {
    fn run(self, stream: &UnixStream) {
        let words = words(&self.id, self.port);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let mut command = self.runner.command(&words);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                debug!("cannot start the docker relay: {err}");
                return;
            }
        };
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        self.pids().insert(pid);
        let copies = copy_both(&mut child, stream);
        let status = child.wait();
        stream.shutdown(Shutdown::Read).ok();
        for copy in copies {
            copy.join().ok();
        }
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            pipe.read_to_string(&mut stderr).ok();
        }
        let code = status.ok().and_then(|status| status.code());
        let last = stderr.lines().rev().find(|line| !line.trim().is_empty());
        if let Some(line) = last {
            debug!("docker relay into {}: {}", self.shown, line.trim());
        }
        if code == Some(NO_TOOL) || code.is_some_and(|code| NO_SHELL.contains(&code)) {
            *self
                .shared
                .failure
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(format!(
                "no bash, nc or socat in {}; publish its port",
                self.shown
            ));
        }
        stream.shutdown(Shutdown::Write).ok();
        kill(pid);
        self.groups.remove(pid);
        self.pids().remove(&pid);
    }

    fn pids(&self) -> std::sync::MutexGuard<'_, BTreeSet<i32>> {
        self.shared
            .pids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Copies `from` into `to` until either ends, through one buffer.
fn copy(from: &mut impl Read, to: &mut impl Write) {
    let mut buffer = [0; 16 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => {
                if to.write_all(&buffer[..read]).is_err() {
                    return;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Copies the stream into the child's stdin and its stdout back; each
/// side closes the other's direction when it ends.
fn copy_both(child: &mut Child, stream: &UnixStream) -> Vec<JoinHandle<()>> {
    let mut copies = Vec::new();
    if let (Some(mut stdin), Ok(mut from)) = (child.stdin.take(), stream.try_clone()) {
        let up = move || copy(&mut from, &mut stdin);
        copies.extend(
            thread::Builder::new()
                .name("querion-relay-up".to_owned())
                .spawn(up)
                .ok(),
        );
    }
    if let (Some(mut stdout), Ok(mut to)) = (child.stdout.take(), stream.try_clone()) {
        let down = move || {
            copy(&mut stdout, &mut to);
            to.shutdown(Shutdown::Write).ok();
        };
        copies.extend(
            thread::Builder::new()
                .name("querion-relay-down".to_owned())
                .spawn(down)
                .ok(),
        );
    }
    copies
}
