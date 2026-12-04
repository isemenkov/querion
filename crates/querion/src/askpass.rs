//! Querion as git's and ssh's askpass program: the helper mode a sync's
//! git starts, and the socket the running Querion answers it on.
//!
//! The helper connects to the socket named by `QUERION_ASKPASS`, writes
//! the prompt and closes its write side; the answer comes back as one
//! byte, `OK` followed by the text or `REFUSED` alone.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use log::{debug, warn};
use querion_editor::Answer;
use rustix::process::Uid;

/// Names the socket in the helper's environment.
pub(crate) const SOCKET_ENV: &str = "QUERION_ASKPASS";

const OK: u8 = 1;
const REFUSED: u8 = 0;
const MAX_PROMPT: u64 = 4096;
const MAX_ANSWER: u64 = 64 * 1024;
/// How long a helper may take to send its prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a question waiting for its answer checks for the end of
/// its job.
const STOP_POLL: Duration = Duration::from_millis(100);

/// Helper mode: asks over `socket` with the first of `args` as the
/// prompt and prints the answer; the exit code, 1 when refused or
/// unanswered.
pub(crate) fn helper(socket: &OsStr, mut args: impl Iterator<Item = std::ffi::OsString>) -> i32 {
    let prompt = args.next().unwrap_or_default();
    ask(
        Path::new(socket),
        prompt.as_bytes(),
        &mut io::stdout().lock(),
    )
}

/// Sends `prompt` to the socket at `path` and writes the answer and a
/// line break to `out`: 0, or 1 when refused or anything fails.
pub(crate) fn ask(path: &Path, prompt: &[u8], out: &mut impl Write) -> i32 {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return 1;
    };
    if stream.write_all(prompt).is_err() || stream.shutdown(Shutdown::Write).is_err() {
        return 1;
    }
    let mut reply = Vec::new();
    let read = (&mut stream).take(MAX_ANSWER + 2).read_to_end(&mut reply);
    let code = match (read, reply.split_first()) {
        (Ok(_), Some((&OK, answer))) if answer.len() as u64 <= MAX_ANSWER => {
            let written = out
                .write_all(answer)
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush());
            i32::from(written.is_err())
        }
        _ => 1,
    };
    wipe(&mut reply);
    code
}

fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

/// The directory the sockets go in: `$XDG_RUNTIME_DIR/querion`, else
/// `querion-<uid>` in the temp dir, made `0700` and owned by `uid`.
///
/// # Errors
///
/// It cannot be made, or another user owns it, or it is no directory.
pub(crate) fn socket_dir(runtime: Option<&OsStr>, uid: Uid) -> io::Result<PathBuf> {
    let dir = match runtime.filter(|dir| !dir.is_empty()) {
        Some(runtime) => Path::new(runtime).join("querion"),
        None => std::env::temp_dir().join(format!("querion-{}", uid.as_raw())),
    };
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid.as_raw() {
        return Err(io::Error::other(format!(
            "{} is not a directory of this user",
            dir.display()
        )));
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// The listening socket of one sync job; dropped, it stops and its file
/// is removed.
#[derive(Debug)]
pub(crate) struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens at `path` (mode `0600`) for helpers of the user `uid`;
    /// `asked` gets each prompt and gives where its answer comes from,
    /// `None` refusing. Questions are answered one at a time.
    ///
    /// # Errors
    ///
    /// The socket cannot be made.
    pub(crate) fn start<F>(path: PathBuf, uid: Uid, asked: F) -> io::Result<Self>
    where
        F: Fn(String) -> Receiver<Option<Answer>> + Send + 'static,
    {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("querion-askpass".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    match stream {
                        Ok(stream) => answer(stream, uid, &asked, &stopping),
                        Err(err) => debug!("askpass connection failed: {err}"),
                    }
                }
            })?;
        Ok(Self {
            path,
            stop,
            thread: Some(thread),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        UnixStream::connect(&self.path).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        fs::remove_file(&self.path).ok();
    }
}

/// Reads one helper's prompt and writes its answer back; a peer of
/// another user is dropped unanswered.
fn answer<F>(mut stream: UnixStream, uid: Uid, asked: &F, stop: &AtomicBool)
where
    F: Fn(String) -> Receiver<Option<Answer>>,
{
    match rustix::net::sockopt::socket_peercred(&stream) {
        Ok(peer) if peer.uid == uid => {}
        Ok(peer) => {
            warn!(
                "askpass: refused a connection of user {}",
                peer.uid.as_raw()
            );
            return;
        }
        Err(err) => {
            warn!("askpass: no peer credentials: {err}");
            return;
        }
    }
    stream.set_read_timeout(Some(PROMPT_TIMEOUT)).ok();
    let mut prompt = Vec::new();
    if (&mut stream)
        .take(MAX_PROMPT)
        .read_to_end(&mut prompt)
        .is_err()
    {
        return;
    }
    let reply = asked(String::from_utf8_lossy(&prompt).into_owned());
    let answer = loop {
        match reply.recv_timeout(STOP_POLL) {
            Ok(answer) => break answer,
            Err(RecvTimeoutError::Timeout) if !stop.load(Ordering::Acquire) => {}
            Err(_) => break None,
        }
    };
    let mut bytes = match &answer {
        Some(answer) => {
            let mut bytes = Vec::with_capacity(answer.as_bytes().len() + 1);
            bytes.push(OK);
            bytes.extend_from_slice(answer.as_bytes());
            bytes
        }
        None => vec![REFUSED],
    };
    stream.write_all(&bytes).ok();
    wipe(&mut bytes);
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::test_dir::TestDir;

    fn uid() -> Uid {
        rustix::process::getuid()
    }

    /// A server in a fresh dir answering every prompt with `reply`, and
    /// the prompts it got.
    fn server(dir: &TestDir, uid: Uid, reply: Option<&str>) -> (Server, Receiver<String>) {
        let (prompts, got) = mpsc::channel();
        let reply = reply.map(str::to_owned);
        let server = Server::start(dir.path().join("askpass-1"), uid, move |prompt| {
            prompts.send(prompt).ok();
            let (tx, rx) = mpsc::channel();
            tx.send(reply.clone().map(Answer::new)).ok();
            rx
        })
        .unwrap_or_else(|err| panic!("{err}"));
        (server, got)
    }

    #[test]
    fn an_answer_goes_back_with_a_line_break() {
        let dir = TestDir::new("askpass-answer");
        let (server, prompts) = server(&dir, uid(), Some("hunter2"));
        let mut out = Vec::new();
        assert_eq!(ask(server.path(), b"Password for 'x': ", &mut out), 0);
        assert_eq!(out, b"hunter2\n");
        assert_eq!(prompts.recv().as_deref(), Ok("Password for 'x': "));
        let mode = fs::metadata(server.path())
            .unwrap_or_else(|err| panic!("{err}"))
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_refusal_exits_1_and_prints_nothing() {
        let dir = TestDir::new("askpass-refused");
        let (server, _prompts) = server(&dir, uid(), None);
        let mut out = Vec::new();
        assert_eq!(ask(server.path(), b"Username: ", &mut out), 1);
        assert_eq!(out, b"");
    }

    #[test]
    fn another_users_peer_is_refused() {
        let dir = TestDir::new("askpass-peer");
        let other = Uid::from_raw(uid().as_raw().wrapping_add(1));
        let (server, prompts) = server(&dir, other, Some("x"));
        let mut out = Vec::new();
        assert_eq!(ask(server.path(), b"Password: ", &mut out), 1);
        assert_eq!(out, b"");
        assert!(prompts.try_recv().is_err(), "never asked");
    }

    #[test]
    fn a_stopped_server_removes_its_socket_and_helpers_exit_1() {
        let dir = TestDir::new("askpass-stopped");
        let (server, _prompts) = server(&dir, uid(), Some("x"));
        let path = server.path().to_path_buf();
        drop(server);
        assert!(!path.exists());
        assert_eq!(ask(&path, b"Password: ", &mut Vec::new()), 1);
    }

    #[test]
    fn a_question_left_unanswered_is_refused_when_the_job_ends() {
        let dir = TestDir::new("askpass-unanswered");
        let (keep, kept) = mpsc::channel();
        let server = Server::start(dir.path().join("askpass-2"), uid(), move |_| {
            let (tx, rx) = mpsc::channel::<Option<Answer>>();
            keep.send(tx).ok();
            rx
        })
        .unwrap_or_else(|err| panic!("{err}"));
        let path = server.path().to_path_buf();
        let helper = thread::spawn(move || ask(&path, b"Password: ", &mut Vec::new()));
        let _held = kept.recv();
        drop(server);
        assert_eq!(helper.join().ok(), Some(1));
    }

    #[test]
    fn the_socket_dir_is_private() {
        let dir = TestDir::new("askpass-dir");
        let created =
            socket_dir(Some(dir.path().as_os_str()), uid()).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(created, dir.path().join("querion"));
        let mode = fs::metadata(&created)
            .unwrap_or_else(|err| panic!("{err}"))
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let other = Uid::from_raw(uid().as_raw().wrapping_add(1));
        assert!(socket_dir(Some(dir.path().as_os_str()), other).is_err());
    }
}
