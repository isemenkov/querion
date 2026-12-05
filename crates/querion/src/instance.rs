//! One Querion per user: the first start listens on a socket in the
//! runtime dir, and every later start, from any directory, hands its
//! files (absolute) and activation token to it and exits, so the running
//! Querion opens a linked window instead.
//!
//! The joining start writes one JSON line, `{"version": 1, "files":
//! [...], "token": ...}`, and reads one back, `{"ok": true}` or `{"ok":
//! false, "error": ...}`.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use querion_editor::path_text;
use rustix::process::Uid;
use serde::{Deserialize, Serialize};
use winit::platform::startup_notify;
use winit::window::ActivationToken;

/// The hand-off's `version`; incompatible changes keep it until 1.0.
pub(crate) const VERSION: u32 = 1;
/// How long a hand-off may take each way before this start runs alone.
const TIMEOUT: Duration = Duration::from_millis(500);
/// How long a start waits for another one checking the socket.
const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_POLL: Duration = Duration::from_millis(10);
/// The longest hand-off line read.
const MAX_LINE: u64 = 1 << 20;
/// The socket's and its lock's name in the runtime dir, without the
/// extension.
const NAME: &str = "querion";
const TOKEN_VAR: &str = "XDG_ACTIVATION_TOKEN";

/// The token a launcher left for this start's window, taken out of the
/// environment so no child inherits it.
///
/// Changes the environment: call it before any other thread starts.
pub(crate) fn take_activation_token() -> Option<ActivationToken> {
    let token = env::var(TOKEN_VAR).ok().filter(|token| !token.is_empty());
    startup_notify::reset_activation_token_env();
    token.map(ActivationToken::from_raw)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct FilePath(#[serde(with = "path_text::serde")] PathBuf);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    version: u32,
    files: Vec<FilePath>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// What a joining start handed over: absolute paths and the token its
/// window takes the focus with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Joined {
    pub(crate) files: Vec<PathBuf>,
    pub(crate) token: Option<String>,
}

/// How this start goes on.
#[derive(Debug)]
pub(crate) enum Claim {
    /// A running Querion took the files; this start exits.
    Joined,
    /// This start owns the socket and answers later starts.
    Own(Listening),
    /// No socket can be used; this start runs alone, as before.
    Alone,
}

/// The bound socket this start owns.
struct Owner {
    path: PathBuf,
    listener: UnixListener,
    uid: Uid,
}

/// Hands `files` and `token` to the running Querion, or else binds the
/// socket; with no `runtime` dir or any socket error, runs alone.
pub(crate) fn claim(runtime: Option<&Path>, files: &[PathBuf], token: Option<&str>) -> Claim {
    let Some(runtime) = runtime.filter(|dir| !dir.as_os_str().is_empty()) else {
        warn!("XDG_RUNTIME_DIR is not set, so this Querion does not link windows");
        return Claim::Alone;
    };
    let uid = rustix::process::getuid();
    match claim_in(runtime, files, token, uid) {
        Ok(claim) => claim,
        Err(err) => {
            warn!("cannot link windows: {err}");
            Claim::Alone
        }
    }
}

fn claim_in(runtime: &Path, files: &[PathBuf], token: Option<&str>, uid: Uid) -> io::Result<Claim> {
    let dir = crate::askpass::socket_dir(Some(runtime.as_os_str()), uid)?;
    let _lock = lock(&dir.join(format!("{NAME}.lock")))?;
    let path = dir.join(format!("{NAME}.sock"));
    match UnixStream::connect(&path) {
        Ok(stream) => {
            hand_off(stream, files, token)?;
            info!("handed over to the running Querion");
            Ok(Claim::Joined)
        }
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            match fs::remove_file(&path) {
                Ok(()) => debug!("removed the stale socket {}", path.display()),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
            let listener = UnixListener::bind(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            debug!("listening for other starts on {}", path.display());
            let owner = Owner {
                path,
                listener,
                uid,
            };
            Ok(Claim::Own(owner.listen()?))
        }
        Err(err) => Err(err),
    }
}

/// The lock file, held exclusively, waited for up to `LOCK_WAIT`.
fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    let until = Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                thread::sleep(LOCK_POLL);
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::other("another start holds the lock"));
            }
            Err(fs::TryLockError::Error(err)) => return Err(err),
        }
    }
}

fn hand_off(mut stream: UnixStream, files: &[PathBuf], token: Option<&str>) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let handoff = Handoff {
        version: VERSION,
        files: files.iter().cloned().map(FilePath).collect(),
        token: token.map(str::to_owned),
    };
    let mut line = serde_json::to_vec(&handoff).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    let mut answer = String::new();
    BufReader::new(stream.take(MAX_LINE)).read_line(&mut answer)?;
    let reply: Reply = serde_json::from_str(&answer).map_err(io::Error::other)?;
    if reply.ok {
        Ok(())
    } else {
        Err(io::Error::other(
            reply.error.unwrap_or_else(|| "refused".to_owned()),
        ))
    }
}

type Deliver = Box<dyn Fn(Joined) + Send>;

/// Hand-offs answered before the editor can take them, then where they
/// go.
#[derive(Default)]
struct Inbox {
    held: Vec<Joined>,
    deliver: Option<Deliver>,
}

impl Inbox {
    fn take(&mut self, joined: Joined) {
        match &self.deliver {
            Some(deliver) => deliver(joined),
            None => self.held.push(joined),
        }
    }
}

/// The owner's socket answering starts from the moment it is bound;
/// dropped, it stops and its file is removed.
pub(crate) struct Listening {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    inbox: Arc<Mutex<Inbox>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Listening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listening")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Listening {
    /// Hands each start's files to `deliver`, the ones answered so far
    /// first.
    pub(crate) fn deliver(&self, deliver: impl Fn(Joined) + Send + 'static) {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        for joined in std::mem::take(&mut inbox.held) {
            deliver(joined);
        }
        inbox.deliver = Some(Box::new(deliver));
    }
}

impl Owner {
    /// Answers each start on a thread of its own.
    fn listen(self) -> io::Result<Listening> {
        let Self {
            path,
            listener,
            uid,
        } = self;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let taking = Arc::clone(&inbox);
        let thread = thread::Builder::new()
            .name("querion-instance".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    match stream {
                        Ok(stream) => answer(&stream, uid, |joined| {
                            taking
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .take(joined);
                        }),
                        Err(err) => debug!("start connection failed: {err}"),
                    }
                }
            })?;
        Ok(Listening {
            path,
            stop,
            inbox,
            thread: Some(thread),
        })
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        UnixStream::connect(&self.path).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        fs::remove_file(&self.path).ok();
    }
}

/// Reads one start's line and answers it; a peer of another user, or a
/// line that is not a hand-off of this version, is refused.
fn answer(stream: &UnixStream, uid: Uid, joined: impl FnOnce(Joined)) {
    match rustix::net::sockopt::socket_peercred(stream) {
        Ok(peer) if peer.uid == uid => {}
        Ok(peer) => {
            warn!("refused a start of user {}", peer.uid.as_raw());
            return;
        }
        Err(err) => {
            debug!("no peer credentials: {err}");
            return;
        }
    }
    stream.set_read_timeout(Some(TIMEOUT)).ok();
    stream.set_write_timeout(Some(TIMEOUT)).ok();
    let mut line = String::new();
    let read = match stream.try_clone() {
        Ok(reader) => BufReader::new(reader.take(MAX_LINE)).read_line(&mut line),
        Err(err) => Err(err),
    };
    let handed = read
        .map_err(|err| err.to_string())
        .and_then(|_| serde_json::from_str::<Handoff>(&line).map_err(|err| err.to_string()))
        .and_then(|handoff| {
            if handoff.version == VERSION {
                Ok(handoff)
            } else {
                Err(format!("version {} is not {VERSION}", handoff.version))
            }
        });
    let reply = match handed {
        Ok(handoff) => {
            joined(Joined {
                files: handoff.files.into_iter().map(|file| file.0).collect(),
                token: handoff.token,
            });
            Reply {
                ok: true,
                error: None,
            }
        }
        Err(error) => {
            warn!("refused a start: {error}");
            Reply {
                ok: false,
                error: Some(error),
            }
        }
    };
    if let Ok(mut bytes) = serde_json::to_vec(&reply) {
        bytes.push(b'\n');
        let mut stream = stream;
        stream.write_all(&bytes).ok();
    }
}

#[cfg(test)]
mod tests;
