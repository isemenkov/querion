//! The host names `tab` completes in the connection form's `ssh`: the
//! `Host` aliases of the user's and the system's OpenSSH client config,
//! following their `Include` lines as ssh does.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use globset::GlobBuilder;
use log::debug;

/// The system-wide client config.
pub(crate) const SYSTEM: &str = "/etc/ssh/ssh_config";
/// Include levels ssh follows, `READCONF_MAX_DEPTH` of OpenSSH.
const MAX_DEPTH: usize = 16;

/// The `Host` names of `~/.ssh/config` under `home`, then of `system`,
/// each once, sorted. Unreadable files and bad includes are logged and
/// skipped.
pub(crate) fn hosts(home: Option<&Path>, system: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(home) = home {
        let dir = home.join(".ssh");
        read(&dir.join("config"), &dir, Some(home), 0, &mut out);
    }
    let dir = system.parent().unwrap_or(Path::new("/"));
    read(system, dir, home, 0, &mut out);
    out.sort_unstable();
    out.dedup();
    out
}

/// The hosts of `file` and of what it includes, relative includes taken
/// from `dir`.
fn read(file: &Path, dir: &Path, home: Option<&Path>, depth: usize, out: &mut Vec<String>) {
    let text = match fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return,
        Err(err) => {
            debug!("cannot read {}: {err}", file.display());
            return;
        }
    };
    let config = querion_remote::ssh_config::parse(&text);
    out.extend(config.hosts);
    for include in config.includes {
        if depth + 1 > MAX_DEPTH {
            debug!("{}: includes nested too deep", file.display());
            return;
        }
        let Some(pattern) = expand(&include, dir, home) else {
            debug!("{}: cannot expand Include {include}", file.display());
            continue;
        };
        for path in glob(&pattern) {
            read(&path, dir, home, depth + 1, out);
        }
    }
}

/// `include` with `~` the home directory and a relative path under
/// `dir`; `None` for `~` without a home.
fn expand(include: &str, dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if include == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = include.strip_prefix("~/") {
        return home.map(|home| home.join(rest));
    }
    let path = Path::new(include);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    })
}

/// The files `pattern` names, each component a glob(7) pattern matched
/// as glob(3) does: sorted, a leading `.` matched only by a `.`.
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for component in pattern.components() {
        let part = match component {
            Component::Normal(part) => part,
            other => {
                for path in &mut found {
                    path.push(other.as_os_str());
                }
                continue;
            }
        };
        let text = part.to_string_lossy();
        if !text.contains(['*', '?', '[']) {
            for path in &mut found {
                path.push(part);
            }
            continue;
        }
        let matcher = match GlobBuilder::new(&text).literal_separator(true).build() {
            Ok(glob) => glob.compile_matcher(),
            Err(err) => {
                debug!("bad Include pattern {}: {err}", pattern.display());
                return Vec::new();
            }
        };
        let dot = text.starts_with('.');
        let mut next = Vec::new();
        for dir in &found {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut names: Vec<_> = entries
                .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
                .filter(|name| dot || !name.as_encoded_bytes().starts_with(b"."))
                .filter(|name| matcher.is_match(Path::new(name)))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|name| dir.join(name)));
        }
        found = next;
    }
    found
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::hosts;
    use crate::test_dir::TestDir;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
    }

    #[test]
    fn includes_are_followed_relative_to_the_ssh_dir_and_from_home() {
        let dir = TestDir::new("ssh-config");
        let home = dir.path().join("home");
        let ssh = home.join(".ssh");
        write(
            &ssh.join("config"),
            "Include config.d/* ~/more missing\nHost top *.lan\n",
        );
        write(&ssh.join("config.d/b"), "Host from-b\n");
        write(&ssh.join("config.d/a"), "Host from-a\n");
        write(&ssh.join("config.d/.hidden"), "Host hidden\n");
        write(&home.join("more"), "Host from-home\n");
        let system = dir.path().join("etc/ssh/ssh_config");
        write(&system, "Include local.conf\nHost sys top\n");
        write(&dir.path().join("etc/ssh/local.conf"), "Host sys-local\n");
        assert_eq!(
            hosts(Some(&home), &system),
            ["from-a", "from-b", "from-home", "sys", "sys-local", "top"]
        );
    }

    #[test]
    fn missing_files_give_nothing() {
        let dir = TestDir::new("ssh-config-none");
        let system = dir.path().join("ssh_config");
        assert_eq!(hosts(Some(dir.path()), &system), Vec::<String>::new());
        assert_eq!(hosts(None, &system), Vec::<String>::new());
    }

    #[test]
    fn an_include_cycle_stops_at_the_depth_cap() {
        let dir = TestDir::new("ssh-config-cycle");
        let home = dir.path().join("home");
        write(&home.join(".ssh/config"), "Host loop\nInclude config\n");
        let system = dir.path().join("ssh_config");
        assert_eq!(hosts(Some(&home), &system), ["loop"]);
    }
}
