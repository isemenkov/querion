//! Running a language's external formatter: the text on stdin, the
//! formatted text on stdout, in its own process group so a hung one and
//! its children can be killed; other short commands run the same way.

use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use querion_core::{ChangeSet, Rope, diff};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::groups::Groups;

/// How long a formatter may take.
pub(crate) const FORMAT_TIMEOUT: Duration = Duration::from_secs(5);
/// Output past this is not read.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

/// The change from `text` to what `command` writes for it, run in `dir`.
///
/// # Errors
///
/// As `output`.
pub(crate) fn external(
    command: &str,
    args: &[String],
    dir: &Path,
    text: &Rope,
    groups: &Groups,
    timeout: Duration,
) -> Result<ChangeSet, String> {
    let formatted = output(command, args, dir, Some(text), groups, timeout)?;
    Ok(diff::diff(&text.to_string(), &formatted))
}

/// What `command` writes to stdout, run in `dir` in its own process
/// group with `input` on stdin, or none.
///
/// # Errors
///
/// The message to show: the command missing or failing with its first
/// stderr line, output that is not UTF-8 or too long, or no answer in
/// `timeout`.
pub(crate) fn output(
    command: &str,
    args: &[String],
    dir: &Path,
    input: Option<&Rope>,
    groups: &Groups,
    timeout: Duration,
) -> Result<String, String> {
    let mut child = Command::new(command)
        .args(args)
        .current_dir(dir)
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => format!("{command} not found"),
            _ => format!("{command} failed to start: {err}"),
        })?;
    let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
    groups.add(pid);
    let stdin = child.stdin.take();
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        kill(pid);
        groups.remove(pid);
        child.wait().ok();
        return Err(format!("{command} failed to start: no pipes"));
    };
    let input = input.cloned();
    let writer = thread::spawn(move || {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            for chunk in input.chunks() {
                if stdin.write_all(chunk.as_bytes()).is_err() {
                    break;
                }
            }
        }
    });
    let errors = thread::spawn(move || {
        let mut out = Vec::new();
        stderr.take(64 * 1024).read_to_end(&mut out).ok();
        out
    });
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let read = stdout.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut out);
        sender.send(read.map(|_| out)).ok();
    });
    let output = receiver.recv_timeout(timeout);
    if output.is_err() {
        kill(pid);
    }
    let status = child.wait();
    kill(pid);
    groups.remove(pid);
    writer.join().ok();
    let errors = errors.join().unwrap_or_default();
    let Ok(output) = output else {
        return Err(format!("{command} timed out"));
    };
    let status = status.map_err(|err| format!("{command} failed: {err}"))?;
    if !status.success() {
        let errors = String::from_utf8_lossy(&errors);
        let first = errors.lines().find(|line| !line.trim().is_empty());
        return Err(match first {
            Some(line) => format!("{command} failed: {}", line.trim()),
            None => format!("{command} failed: {status}"),
        });
    }
    let unreadable = || format!("{command} gave unreadable output");
    let output = output.map_err(|_| unreadable())?;
    if output.len() > MAX_OUTPUT {
        return Err(unreadable());
    }
    String::from_utf8(output).map_err(|_| unreadable())
}

fn kill(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid) {
        kill_process_group(pid, Signal::KILL).ok();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn run(script: &str, args: &[&str], text: &str, timeout: Duration) -> Result<String, String> {
        let dir = std::env::temp_dir();
        let mut all = vec!["-c".to_owned(), script.to_owned(), "fmt".to_owned()];
        all.extend(args.iter().map(|arg| (*arg).to_owned()));
        let rope = Rope::from_str(text);
        let groups = Groups::default();
        let changes = external("sh", &all, &dir, &rope, &groups, timeout)?;
        assert_eq!(groups.pids(), Vec::<i32>::new());
        let mut formatted = rope;
        changes
            .apply(&mut formatted)
            .unwrap_or_else(|err| panic!("{err}"));
        Ok(formatted.to_string())
    }

    #[test]
    fn the_output_replaces_the_text() {
        assert_eq!(
            run("tr a-z A-Z", &[], "fn a() {}\n", FORMAT_TIMEOUT),
            Ok("FN A() {}\n".to_owned())
        );
        assert_eq!(
            run(
                "cat; printf '%s\\n' \"$1\"",
                &["/w/a.rs"],
                "x\n",
                FORMAT_TIMEOUT
            ),
            Ok("x\n/w/a.rs\n".to_owned())
        );
    }

    #[test]
    fn failures_give_the_first_stderr_line() {
        assert_eq!(
            run(
                "cat >/dev/null; echo '' >&2; echo 'error: bad' >&2; echo more >&2; exit 2",
                &[],
                "x",
                FORMAT_TIMEOUT
            ),
            Err("sh failed: error: bad".to_owned())
        );
        assert_eq!(
            run("cat >/dev/null; exit 3", &[], "x", FORMAT_TIMEOUT),
            Err("sh failed: exit status: 3".to_owned())
        );
        assert_eq!(
            run("cat >/dev/null; printf '\\377'", &[], "x", FORMAT_TIMEOUT),
            Err("sh gave unreadable output".to_owned())
        );
        let groups = Groups::default();
        assert_eq!(
            external(
                "querion-no-such-formatter",
                &[],
                &std::env::temp_dir(),
                &Rope::new(),
                &groups,
                FORMAT_TIMEOUT
            )
            .err(),
            Some("querion-no-such-formatter not found".to_owned())
        );
    }

    #[test]
    fn a_hung_formatter_and_its_child_are_killed() {
        let marker = std::env::temp_dir().join(format!("querion-fmt-{}", std::process::id()));
        let script = format!("sleep 30 & echo $! > {}; wait", marker.display());
        let started = Instant::now();
        assert_eq!(
            run(&script, &[], "x", Duration::from_secs(2)),
            Err("sh timed out".to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        let child = std::fs::read_to_string(&marker).unwrap_or_default();
        std::fs::remove_file(&marker).ok();
        let pid = child.trim().parse::<i32>().unwrap_or_default();
        assert!(pid > 0);
        let alive = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(") ")
                    .is_some_and(|(_, rest)| !rest.starts_with('Z'))
            })
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while alive() {
            assert!(Instant::now() < deadline, "child {pid} still runs");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn output_runs_without_input_in_the_dir() {
        let dir = std::env::temp_dir();
        let groups = Groups::default();
        let args = ["-c".to_owned(), "pwd; test -t 0 || cat".to_owned()];
        let printed = output("sh", &args, &dir, None, &groups, FORMAT_TIMEOUT);
        assert_eq!(printed, Ok(format!("{}\n", dir.display())));
        assert_eq!(groups.pids(), Vec::<i32>::new());
    }
}
