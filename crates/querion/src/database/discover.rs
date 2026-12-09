//! The database servers listening where the connection form's ssh host
//! is, or on this machine: `/proc/net` read there.

use std::fs;
use std::io::Read;
use std::time::Instant;

use querion_config::discover::{self, Listener, Unread};

use super::docker::{Failed, LOOKUP_WAIT, Runner};
use crate::groups::Groups;

/// Bytes of `/proc/net` read at most; a busy host lists many sockets.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const FILES: [&str; 3] = ["tcp", "tcp6", "unix"];

/// The servers listening where `runner` runs: read here directly, else
/// by one shell over its ssh master.
///
/// # Errors
///
/// Why they were not read.
pub(crate) fn listening(runner: &Runner, groups: &Groups) -> Result<Vec<Listener>, String> {
    let Some(remote) = &runner.remote else {
        let output = local_output();
        return discover::parse(&output).map_err(|_| "this machine has no /proc/net".to_owned());
    };
    let host = &remote.host;
    let deadline = Instant::now() + LOOKUP_WAIT;
    let output = runner
        .run_command(
            runner.shell(discover::SCRIPT),
            (deadline, OUTPUT_LIMIT),
            groups,
        )
        .map_err(|failed| match failed {
            Failed::TimedOut => format!("{host} did not answer in {}s", LOOKUP_WAIT.as_secs()),
            Failed::Missing => format!("{host} has no sh"),
            Failed::Other(why) => format!("cannot read /proc/net on {host}: {why}"),
        })?;
    let text = String::from_utf8_lossy(&output.stdout);
    discover::parse(&text).map_err(|unread| match unread {
        Unread::NoProcNet => format!("{host} has no /proc/net"),
        Unread::NotRun if output.last.is_empty() => format!("cannot read /proc/net on {host}"),
        Unread::NotRun => format!("cannot read /proc/net on {host}: {}", output.last),
    })
}

/// This machine's files as `SCRIPT` prints them.
fn local_output() -> String {
    let mut output = String::new();
    for file in FILES {
        output.push_str(discover::MARKER);
        output.push_str(file);
        output.push('\n');
        if let Ok(opened) = fs::File::open(format!("/proc/net/{file}")) {
            let mut text = String::new();
            opened
                .take(OUTPUT_LIMIT as u64)
                .read_to_string(&mut text)
                .ok();
            output.push_str(&text);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use querion_config::Engine;
    use querion_config::discover::Listen;

    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn this_machine_s_listening_sockets_are_found() {
        let dir = TestDir::new("discover-local");
        let path = dir.path().join(".s.PGSQL.5439");
        let _listener = UnixListener::bind(&path).unwrap_or_else(|err| panic!("{err}"));
        let runner = Runner {
            program: "docker".into(),
            context: None,
            remote: None,
            asker: None,
        };
        let found = listening(&runner, &Groups::default()).unwrap_or_else(|err| panic!("{err}"));
        let want = Listener {
            engine: Engine::Postgres,
            at: Listen::Directory {
                path: dir.path().display().to_string(),
                port: 5439,
            },
        };
        assert!(found.contains(&want), "{found:?}");
    }
}
