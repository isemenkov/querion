//! Opening a web link in the browser.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use log::warn;

pub(crate) const OPENER: &str = "xdg-open";

/// Starts `program` on `url` and does not wait for it, since on some
/// setups it runs until the browser exits; a thread of its own reaps it.
/// `Err` is the message to show.
pub(crate) fn open(program: &Path, url: &str) -> Result<(), String> {
    let mut child = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => format!("{OPENER} not found"),
            _ => format!("{OPENER} failed: {err}"),
        })?;
    let waiter = thread::Builder::new()
        .name("querion-opener".to_owned())
        .spawn(move || {
            if let Err(err) = child.wait() {
                warn!("cannot wait for {OPENER}: {err}");
            }
        });
    if let Err(err) = waiter {
        warn!("cannot wait for {OPENER}: {err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::test_dir::TestDir;

    fn script(dir: &TestDir, body: &str, mode: u32) -> std::path::PathBuf {
        let path = dir.path().join(OPENER);
        fs::write(&path, body).unwrap_or_else(|err| panic!("{err}"));
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .unwrap_or_else(|err| panic!("{err}"));
        path
    }

    #[test]
    fn the_opener_gets_the_link() {
        let dir = TestDir::new("link");
        let out = dir.path().join("out");
        let program = script(
            &dir,
            &format!(
                "#!/bin/sh\nprintf '%s' \"$1\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\n",
                out.display()
            ),
            0o755,
        );
        assert_eq!(open(&program, "https://x.dev/E0308?a=1&b"), Ok(()));
        let until = Instant::now() + Duration::from_secs(10);
        while !out.exists() {
            assert!(Instant::now() < until, "the opener wrote nothing");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read_to_string(&out).ok().as_deref(),
            Some("https://x.dev/E0308?a=1&b")
        );
    }

    #[test]
    fn a_missing_or_unrunnable_opener_says_so() {
        let dir = TestDir::new("link");
        assert_eq!(
            open(&dir.path().join("gone"), "https://x"),
            Err("xdg-open not found".to_owned())
        );
        let program = script(&dir, "#!/bin/sh\n", 0o644);
        let failed = open(&program, "https://x");
        assert!(
            failed
                .as_ref()
                .is_err_and(|message| message.starts_with("xdg-open failed: ")),
            "{failed:?}"
        );
    }
}
