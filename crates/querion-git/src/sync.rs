/// One of the commands that talk to a remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncCommand {
    Fetch,
    Pull,
    Push,
}

impl SyncCommand {
    /// Its git name, which messages start with.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Pull => "pull",
            Self::Push => "push",
        }
    }
}

/// Set for push, pull and fetch: nothing prompts on a terminal, and
/// messages stay in English for the parsing here. Git LFS runs as
/// configured, so a pull checks out the real files.
pub const SYNC_ENV: &[(&str, &str)] = &[("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")];

/// Every remote's URL as `remote.<name>.url <url>` lines; exits 1 with
/// no output when there is none.
pub const REMOTES_ARGS: &[&str] = &["config", "--get-regexp", r"^remote\..*\.url$"];

/// Fast-forward only, whatever `pull.rebase` says.
pub const PULL_ARGS: &[&str] = &["pull", "--no-rebase", "--ff-only", "--progress"];

/// The local branches with their upstream and its remote, NUL between,
/// one per line.
pub const UPSTREAM_ARGS: &[&str] = &[
    "for-each-ref",
    "--format=%(refname)%00%(upstream:short)%00%(upstream:remotename)",
    "refs/heads/",
];

/// `fetch` from `remote`, or from every remote without one, refs gone
/// from the remote pruned.
#[must_use]
pub fn fetch_args(remote: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["fetch", "--prune", "--progress"].map(str::to_owned).into();
    args.push(remote.map_or_else(|| "--all".to_owned(), str::to_owned));
    args
}

/// `push` to the upstream, or of `branch` to `remote` setting it as the
/// upstream.
#[must_use]
pub fn push_args(to: Option<(&str, &str)>) -> Vec<String> {
    let mut args: Vec<String> = vec!["push".to_owned(), "--progress".to_owned()];
    if let Some((remote, branch)) = to {
        args.extend([
            "--set-upstream".to_owned(),
            remote.to_owned(),
            branch.to_owned(),
        ]);
    }
    args
}

/// The commits in `to` and not in `from`, as a count.
#[must_use]
pub fn count_args(from: &str, to: &str) -> Vec<String> {
    vec![
        "rev-list".to_owned(),
        "--count".to_owned(),
        format!("{from}..{to}"),
    ]
}

/// A branch's upstream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    /// `origin/main`.
    pub name: String,
    /// `origin`; empty for an upstream in the same repository.
    pub remote: String,
}

/// The upstream of `branch` in what `UPSTREAM_ARGS` printed.
#[must_use]
pub fn parse_upstream(out: &[u8], branch: &str) -> Option<Upstream> {
    let text = String::from_utf8_lossy(out);
    let refname = format!("refs/heads/{branch}");
    text.lines().find_map(|line| {
        let mut fields = line.split('\0');
        if fields.next()? != refname {
            return None;
        }
        let name = fields.next()?;
        let remote = fields.next().unwrap_or("");
        (!name.is_empty()).then(|| Upstream {
            name: name.to_owned(),
            remote: remote.to_owned(),
        })
    })
}

/// A configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
}

/// The remotes `REMOTES_ARGS` printed, in config order, the first URL of
/// each.
#[must_use]
pub fn parse_remotes(out: &[u8]) -> Vec<Remote> {
    let text = String::from_utf8_lossy(out);
    let mut remotes: Vec<Remote> = Vec::new();
    for line in text.lines() {
        let (key, url) = line.split_once(' ').unwrap_or((line, ""));
        let Some(name) = key
            .strip_prefix("remote.")
            .and_then(|key| key.strip_suffix(".url"))
        else {
            continue;
        };
        if name.is_empty() || remotes.iter().any(|remote| remote.name == name) {
            continue;
        }
        remotes.push(Remote {
            name: name.to_owned(),
            url: url.to_owned(),
        });
    }
    remotes
}

/// Lines kept of a sync's stderr; later ones are dropped.
const KEPT_LINES: usize = 1000;
/// Bytes kept of one line.
const LINE_BYTES: usize = 1024;

/// The stderr of a push, pull or fetch read as it comes: progress
/// segments end in `\r`, lines in `\n`.
#[derive(Debug, Default)]
pub struct SyncOutput {
    partial: Vec<u8>,
    lines: Vec<String>,
}

impl SyncOutput {
    /// Takes `bytes`; the newest progress they end a segment of, as
    /// `receiving objects 45%`.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<String> {
        let mut progress = None;
        for &byte in bytes {
            match byte {
                b'\r' | b'\n' => {
                    let segment = String::from_utf8_lossy(&self.partial).into_owned();
                    self.partial.clear();
                    if let Some(found) = parse_progress(&segment) {
                        progress = Some(found);
                    }
                    if byte == b'\n' && self.lines.len() < KEPT_LINES {
                        self.lines.push(segment);
                    }
                }
                byte if self.partial.len() < LINE_BYTES => self.partial.push(byte),
                _ => {}
            }
        }
        progress
    }

    /// The text after the last line break, kept as a line.
    pub fn finish(&mut self) {
        if !self.partial.is_empty() {
            let segment = String::from_utf8_lossy(&self.partial).into_owned();
            self.partial.clear();
            if self.lines.len() < KEPT_LINES {
                self.lines.push(segment);
            }
        }
    }

    /// The whole lines read so far.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The line saying why the command failed, its `fatal:` or `error:`
    /// cut: the first such line or `! [...]` ref line, else the first
    /// line that is no progress or hint.
    #[must_use]
    pub fn error_line(&self) -> String {
        let lines = self.lines.iter().map(|line| line.trim());
        let marked = lines.clone().find_map(|line| {
            ["fatal:", "error:", "!"]
                .iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .map(str::trim)
                .filter(|rest| !rest.is_empty())
        });
        marked
            .or_else(|| {
                lines.clone().find(|line| {
                    !line.is_empty()
                        && parse_progress(line).is_none()
                        && !line.starts_with("hint:")
                        && !line.starts_with("remote:")
                })
            })
            .unwrap_or("no message")
            .to_owned()
    }

    /// Whether a `--ff-only` pull found the branches diverged.
    #[must_use]
    pub fn diverged(&self) -> bool {
        self.lines
            .iter()
            .any(|line| line.contains("Not possible to fast-forward"))
    }

    /// Whether a push was rejected because the remote has commits the
    /// branch lacks.
    #[must_use]
    pub fn rejected(&self) -> bool {
        self.lines.iter().any(|line| {
            line.trim_start().starts_with("! [rejected]")
                && (line.contains("(fetch first)") || line.contains("(non-fast-forward)"))
        })
    }

    /// Whether a push had nothing to send.
    #[must_use]
    pub fn up_to_date(&self) -> bool {
        self.lines
            .iter()
            .any(|line| line.trim() == "Everything up-to-date")
    }
}

/// `Receiving objects:  45% (1/2)` as `receiving objects 45%`, also
/// after `remote: `; `None` for any other text. Git writes the count
/// after the percent in every progress line that has one.
#[must_use]
pub fn parse_progress(segment: &str) -> Option<String> {
    let segment = segment.trim();
    let segment = segment.strip_prefix("remote:").unwrap_or(segment).trim();
    let (phase, rest) = segment.split_once(':')?;
    if phase.is_empty() || !phase.chars().all(|c| c.is_ascii_alphabetic() || c == ' ') {
        return None;
    }
    let rest = rest.trim_start();
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    if digits == 0 || !rest[digits..].starts_with("% (") {
        return None;
    }
    Some(format!(
        "{} {}%",
        phase.trim().to_ascii_lowercase(),
        &rest[..digits]
    ))
}

/// Whether an askpass prompt asks for a secret: it names a password,
/// passphrase, PIN or token. Usernames and host-key questions are not.
#[must_use]
pub fn is_secret(prompt: &str) -> bool {
    prompt
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .any(|word| {
            word == "pin"
                || word.starts_with("password")
                || word.starts_with("passphrase")
                || word.starts_with("token")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(text: &[u8]) -> SyncOutput {
        let mut output = SyncOutput::default();
        output.feed(text);
        output.finish();
        output
    }

    #[test]
    fn args_pick_the_remote_or_all() {
        assert_eq!(
            fetch_args(Some("origin")),
            ["fetch", "--prune", "--progress", "origin"]
        );
        assert_eq!(
            fetch_args(None),
            ["fetch", "--prune", "--progress", "--all"]
        );
        assert_eq!(push_args(None), ["push", "--progress"]);
        assert_eq!(
            push_args(Some(("up", "topic"))),
            ["push", "--progress", "--set-upstream", "up", "topic"]
        );
        assert_eq!(count_args("a", "b"), ["rev-list", "--count", "a..b"]);
    }

    #[test]
    fn the_upstream_is_the_branchs_own() {
        let out = b"refs/heads/main\0origin/main\0origin\nrefs/heads/main/x\0up/x\0up\nrefs/heads/new\0\0\n";
        assert_eq!(
            parse_upstream(out, "main"),
            Some(Upstream {
                name: "origin/main".to_owned(),
                remote: "origin".to_owned(),
            })
        );
        assert_eq!(
            parse_upstream(out, "main/x").map(|up| up.remote),
            Some("up".to_owned())
        );
        assert_eq!(parse_upstream(out, "new"), None);
        assert_eq!(parse_upstream(out, "gone"), None);
    }

    #[test]
    fn remotes_keep_their_order_and_first_url() {
        let out = b"remote.origin.url git@host:a.git\nremote.my.fork.url https://h/b\nremote.origin.url other\n";
        assert_eq!(
            parse_remotes(out),
            [
                Remote {
                    name: "origin".to_owned(),
                    url: "git@host:a.git".to_owned(),
                },
                Remote {
                    name: "my.fork".to_owned(),
                    url: "https://h/b".to_owned(),
                },
            ]
        );
        assert_eq!(parse_remotes(b""), []);
    }

    #[test]
    fn progress_is_the_newest_phase_and_percent() {
        let mut output = SyncOutput::default();
        assert_eq!(
            output.feed(b"remote: Counting objects:  10% (1/10)\rremote: Counting objects: 100% (10/10), done.\n"),
            Some("counting objects 100%".to_owned())
        );
        assert_eq!(
            output.feed(b"Receiving objects:  45% (5/11), 1.20 MiB | 2.00 MiB/s\r"),
            Some("receiving objects 45%".to_owned())
        );
        assert_eq!(output.feed(b"Receiving obj"), None);
        assert_eq!(
            output.feed(b"ects:  90% (10/11)\r"),
            Some("receiving objects 90%".to_owned())
        );
        assert_eq!(output.feed(b"From /r\n"), None);
        assert_eq!(
            output.lines(),
            ["remote: Counting objects: 100% (10/10), done.", "From /r"]
        );
        for text in [
            "From /r",
            "fatal: 50% gone",
            "Total 3 (delta 0)",
            "x: %",
            "Enumerating objects: 5, done.",
        ] {
            assert_eq!(parse_progress(text), None, "{text}");
        }
    }

    #[test]
    fn the_error_line_is_the_first_saying_why() {
        let rejected = output(
            b"To /r.git\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to '/r.git'\nhint: Updates were rejected\n",
        );
        assert!(rejected.rejected());
        assert_eq!(
            rejected.error_line(),
            "[rejected]        main -> main (fetch first)"
        );
        let fatal = output(b"hint: x\nfatal: Not possible to fast-forward, aborting.");
        assert!(fatal.diverged());
        assert_eq!(
            fatal.error_line(),
            "Not possible to fast-forward, aborting."
        );
        let plain = output(b"Counting objects: 100% (1/1)\nhint: y\nsomething odd\n");
        assert_eq!(plain.error_line(), "something odd");
        assert_eq!(output(b"").error_line(), "no message");
        let declined = output(b" ! [remote rejected] main -> main (hook declined)\n");
        assert!(!declined.rejected());
        assert!(output(b"Everything up-to-date\n").up_to_date());
    }

    #[test]
    fn kept_lines_and_bytes_are_capped() {
        let mut output = SyncOutput::default();
        output.feed(&vec![b'x'; LINE_BYTES * 2]);
        output.feed(b"\n");
        for _ in 0..KEPT_LINES + 5 {
            output.feed(b"line\n");
        }
        assert_eq!(output.lines().len(), KEPT_LINES);
        assert_eq!(output.lines()[0].len(), LINE_BYTES);
    }

    #[test]
    fn secrets_are_told_from_plain_questions() {
        for prompt in [
            "Password for 'https://me@github.com': ",
            "Enter passphrase for key '/home/me/.ssh/id_ed25519': ",
            "Enter PIN for 'ECDSA-SK key': ",
            "Personal access token: ",
            "me@host's password: ",
        ] {
            assert!(is_secret(prompt), "{prompt}");
        }
        for prompt in [
            "Username for 'https://github.com': ",
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
            "Typing pins: ",
        ] {
            assert!(!is_secret(prompt), "{prompt}");
        }
    }
}
