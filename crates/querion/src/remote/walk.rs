//! The file picker's listing over SFTP: the local walk's rules, with up
//! to `DIRS` directories read at once, each directory's entries in file
//! name order but directories in the order their listings arrive.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Instant;

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use log::debug;
use querion_remote::Entry;

use super::client::{Session, path_of};
use super::files;
use crate::walk::{BATCH_TIME, Listed, Walk};

/// Directories listed at once.
pub(crate) const DIRS: usize = 16;

/// The ignore rules of one directory and those of the ones above it.
#[derive(Debug)]
struct Rules {
    /// Its `.ignore` then its `.gitignore`, which come before the parent's.
    own: Vec<Gitignore>,
    parent: Option<Arc<Rules>>,
}

impl Rules {
    fn matched(&self, path: &Path, is_dir: bool, root_only: &[Gitignore]) -> bool {
        let mut rules = Some(self);
        while let Some(at) = rules {
            for rule in &at.own {
                match rule.matched(path, is_dir) {
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                    Match::None => {}
                }
            }
            rules = at.parent.as_deref();
        }
        root_only
            .iter()
            .find_map(|rule| match rule.matched(path, is_dir) {
                Match::Ignore(_) => Some(true),
                Match::Whitelist(_) => Some(false),
                Match::None => None,
            })
            .unwrap_or(false)
    }
}

/// The rules in the files `names` of `dir` that exist among `entries`.
fn rules_of(session: &Session, dir: &Path, entries: &[Entry], names: &[&str]) -> Vec<Gitignore> {
    names
        .iter()
        .filter(|name| entries.iter().any(|entry| entry.name == name.as_bytes()))
        .filter_map(|name| rules_in(session, dir, &dir.join(name)))
        .collect()
}

fn rules_in(session: &Session, dir: &Path, file: &Path) -> Option<Gitignore> {
    let (bytes, _) = files::read_bytes(session, file).ok()?;
    let mut builder = GitignoreBuilder::new(dir);
    for line in String::from_utf8_lossy(&bytes).lines() {
        builder.add_line(Some(file.to_path_buf()), line).ok();
    }
    builder
        .build()
        .inspect_err(|err| debug!("file picker: {}: {err}", file.display()))
        .ok()
}

struct Queue {
    dirs: VecDeque<(PathBuf, Option<Arc<Rules>>)>,
    busy: usize,
}

/// A label or the end of one directory.
enum Found {
    File(String),
}

/// Lists the files under the walk's root over `session`; as `Walk::run`.
pub(crate) fn run(
    session: &Session,
    walk: &Walk,
    stop: &AtomicBool,
    mut deliver: impl FnMut(Listed),
) -> Listed {
    if let Err(err) = files::read_dir(session, &walk.root) {
        return walk.failed(err.to_string());
    }
    let root = walk.root.clone();
    let mut root_only = Vec::new();
    if let Some(exclude) = rules_in(session, &root, &root.join(".git/info/exclude")) {
        root_only.push(exclude);
    }
    if walk.global
        && let Some(global) = rules_in(session, &root, &session.home.join(".config/git/ignore"))
    {
        root_only.push(global);
    }
    let queue = Mutex::new(Queue {
        dirs: VecDeque::from([(root.clone(), None)]),
        busy: 0,
    });
    let ready = Condvar::new();
    let halt = AtomicBool::new(false);
    let (found, labels) = mpsc::channel::<Found>();
    let lock = || {
        queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    thread::scope(|scope| {
        for _ in 0..DIRS {
            let found = found.clone();
            let (queue_lock, ready, halt, root, root_only) =
                (&lock, &ready, &halt, &root, &root_only);
            scope.spawn(move || {
                loop {
                    let next = {
                        let mut queue = queue_lock();
                        loop {
                            if halt.load(Ordering::Relaxed) {
                                break None;
                            }
                            if let Some(dir) = queue.dirs.pop_front() {
                                queue.busy += 1;
                                break Some(dir);
                            }
                            if queue.busy == 0 {
                                break None;
                            }
                            queue = ready
                                .wait(queue)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let Some((dir, parent)) = next else {
                        ready.notify_all();
                        return;
                    };
                    let subdirs = list_dir(session, root, &dir, parent, root_only, &found);
                    let mut queue = queue_lock();
                    queue.busy -= 1;
                    queue.dirs.extend(subdirs);
                    drop(queue);
                    ready.notify_all();
                }
            });
        }
        drop(found);
        let mut batch = Vec::new();
        let mut count = 0;
        let mut sent = Instant::now();
        let mut end = None;
        for Found::File(label) in &labels {
            if end.is_some() {
                continue;
            }
            if stop.load(Ordering::Relaxed) {
                halt.store(true, Ordering::Relaxed);
                ready.notify_all();
                end = Some(walk_done(walk, Vec::new(), false));
                continue;
            }
            if count == walk.cap {
                halt.store(true, Ordering::Relaxed);
                ready.notify_all();
                end = Some(walk_done(walk, std::mem::take(&mut batch), true));
                continue;
            }
            count += 1;
            batch.push(label);
            if batch.len() >= walk.batch || sent.elapsed() >= BATCH_TIME {
                deliver(Listed::Batch {
                    picker: walk.picker,
                    labels: std::mem::take(&mut batch),
                });
                sent = Instant::now();
            }
        }
        if stop.load(Ordering::Relaxed) && end.is_none() {
            end = Some(walk_done(walk, Vec::new(), false));
        }
        end.unwrap_or_else(|| walk_done(walk, batch, false))
    })
}

fn walk_done(walk: &Walk, labels: Vec<String>, capped: bool) -> Listed {
    Listed::Done {
        picker: walk.picker,
        labels,
        capped,
    }
}

/// Sends the files of `dir` and returns its directories to list.
fn list_dir(
    session: &Session,
    root: &Path,
    dir: &Path,
    parent: Option<Arc<Rules>>,
    root_only: &[Gitignore],
    found: &mpsc::Sender<Found>,
) -> Vec<(PathBuf, Option<Arc<Rules>>)> {
    let mut entries = match files::read_dir(session, dir) {
        Ok(entries) => entries,
        Err(err) => {
            debug!("file picker: {}: {err}", dir.display());
            return Vec::new();
        }
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let rules = Arc::new(Rules {
        own: rules_of(session, dir, &entries, &[".ignore", ".gitignore"]),
        parent,
    });
    let links: Vec<PathBuf> = entries
        .iter()
        .filter(|entry| entry.attrs.is_symlink() && !entry.name.starts_with(b"."))
        .map(|entry| dir.join(path_of(entry.name.clone())))
        .collect();
    let mut linked = files::stat_many(session, &links).into_iter();
    let mut subdirs = Vec::new();
    for entry in entries {
        if entry.name.starts_with(b".") {
            continue;
        }
        let path = dir.join(path_of(entry.name));
        let is_dir = entry.attrs.is_dir();
        let is_file = if entry.attrs.is_symlink() {
            linked
                .next()
                .is_some_and(|attrs| attrs.is_ok_and(|a| a.is_regular()))
        } else {
            entry.attrs.is_regular()
        };
        if !(is_dir || is_file) || rules.matched(&path, is_dir, root_only) {
            continue;
        }
        if is_dir {
            subdirs.push((path, Some(Arc::clone(&rules))));
            continue;
        }
        match path.strip_prefix(root).ok().and_then(Path::to_str) {
            Some(label) => {
                if found.send(Found::File(label.to_owned())).is_err() {
                    return Vec::new();
                }
            }
            None => debug!("file picker: skipping {}", path.display()),
        }
    }
    subdirs
}

/// One entry of a directory as the explorer lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) name: String,
    pub(crate) is_dir: bool,
    pub(crate) is_file: bool,
    pub(crate) link: Option<String>,
}

/// The entries of `dir` as `list_dir::entries` gives them locally: unless
/// `hidden`, dot-files and what the ignore files of `dir` and of its
/// ancestors up to `root` leave out are dropped. Symlinks are the kind
/// they point to, with their target. Names that are not UTF-8 are
/// skipped.
pub(crate) fn dir_entries(
    session: &Session,
    root: &Path,
    dir: &Path,
    hidden: bool,
    global: bool,
) -> std::io::Result<Vec<Listing>> {
    let mut entries = files::read_dir(session, dir)?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut rules: Option<Arc<Rules>> = None;
    let mut root_only = Vec::new();
    if !hidden {
        let top = if dir.starts_with(root) { root } else { dir };
        if let Some(exclude) = rules_in(session, top, &top.join(".git/info/exclude")) {
            root_only.push(exclude);
        }
        if global
            && let Some(rule) = rules_in(session, top, &session.home.join(".config/git/ignore"))
        {
            root_only.push(rule);
        }
        let mut chain: Vec<&Path> = dir.ancestors().take_while(|a| a.starts_with(top)).collect();
        chain.reverse();
        for at in chain {
            let own: Vec<Gitignore> = [".ignore", ".gitignore"]
                .iter()
                .filter_map(|name| rules_in(session, at, &at.join(name)))
                .collect();
            rules = Some(Arc::new(Rules { own, parent: rules }));
        }
    }
    let links: Vec<PathBuf> = entries
        .iter()
        .filter(|entry| entry.attrs.is_symlink())
        .map(|entry| dir.join(path_of(entry.name.clone())))
        .collect();
    let tickets: Vec<_> = links
        .iter()
        .map(|path| {
            session.send(&querion_remote::Request::Readlink {
                path: super::client::bytes(path),
            })
        })
        .collect();
    let mut targets =
        tickets.into_iter().map(
            |ticket| match ticket.and_then(super::client::Ticket::wait) {
                Ok(querion_remote::Reply::Name(mut names)) if names.len() == 1 => {
                    Some(String::from_utf8_lossy(&std::mem::take(&mut names[0].name)).into_owned())
                }
                _ => None,
            },
        );
    let mut linked = files::stat_many(session, &links).into_iter();
    let mut out = Vec::new();
    for entry in entries {
        let is_symlink = entry.attrs.is_symlink();
        let (pointed, link) = if is_symlink {
            (linked.next().and_then(Result::ok), targets.next().flatten())
        } else {
            (Some(entry.attrs.clone()), None)
        };
        let Ok(name) = String::from_utf8(entry.name) else {
            continue;
        };
        if !hidden && name.starts_with('.') {
            continue;
        }
        let is_dir = pointed.as_ref().is_some_and(querion_remote::Attrs::is_dir);
        let is_file = pointed
            .as_ref()
            .is_some_and(querion_remote::Attrs::is_regular);
        if let Some(rules) = &rules
            && rules.matched(&dir.join(&name), entry.attrs.is_dir(), &root_only)
        {
            continue;
        }
        out.push(Listing {
            name,
            is_dir,
            is_file,
            link,
        });
    }
    Ok(out)
}
