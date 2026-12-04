//! Directories watched through one inotify instance, read on the worker
//! executor; changes come out per key, debounced.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::warn;
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;
use smol::channel::{self, Receiver, Sender};
use smol::future::{self, FutureExt};
use smol::{Async, Timer};

/// How long changes of one key gather before they come out together.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(200);
const READ_BUFFER: usize = 16 * 1024;

/// A directory to watch, and with `recursive` every directory below it,
/// also those made later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dir {
    pub(crate) path: PathBuf,
    pub(crate) recursive: bool,
}

/// What one key watches; paths `ignore` accepts change nothing.
#[derive(Debug, Clone)]
pub(crate) struct Spec {
    pub(crate) dirs: Vec<Dir>,
    pub(crate) ignore: fn(&Path) -> bool,
}

/// What comes out of the watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Changed<K> {
    /// The paths that changed under `key` within one debounce window.
    Paths(K, BTreeSet<PathBuf>),
    /// The kernel dropped events: anything may have changed.
    Overflow,
    /// The watcher stopped; nothing is watched any more.
    Stopped,
}

enum Command<K> {
    Watch(K, Spec),
    Unwatch(K),
}

/// The side the UI thread keeps: watches are added and removed through
/// it. Dropping it stops the watcher.
pub(crate) struct Watcher<K> {
    commands: Sender<Command<K>>,
}

impl<K> fmt::Debug for Watcher<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Watcher").finish_non_exhaustive()
    }
}

pub(crate) type Sink<K> = Arc<dyn Fn(Changed<K>) + Send + Sync>;

impl<K: Ord + Clone + fmt::Debug + Send + 'static> Watcher<K> {
    /// The watcher and the task that runs it, to be spawned on an
    /// executor; the task ends when the watcher is dropped or reading
    /// fails, without delivering `Stopped` itself.
    ///
    /// # Errors
    ///
    /// When no inotify instance can be made.
    pub(crate) fn start(
        sink: Sink<K>,
    ) -> io::Result<(Self, impl Future<Output = ()> + Send + 'static)> {
        let fd = inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
        let fd = Async::new(fd)?;
        let (commands, received) = channel::unbounded();
        let task = run(fd, received, sink);
        Ok((Self { commands }, task))
    }

    /// Watches `spec` for `key`, in place of what it watched before.
    pub(crate) fn watch(&self, key: K, spec: Spec) {
        self.commands.try_send(Command::Watch(key, spec)).ok();
    }

    pub(crate) fn unwatch(&self, key: K) {
        self.commands.try_send(Command::Unwatch(key)).ok();
    }
}

enum Wake<K> {
    Command(Option<Command<K>>),
    Readable(io::Result<()>),
    Due,
}

async fn run<K: Ord + Clone + fmt::Debug>(
    fd: Async<OwnedFd>,
    commands: Receiver<Command<K>>,
    sink: Sink<K>,
) {
    let mut watches = Watches::default();
    let mut pending: BTreeMap<K, (Instant, BTreeSet<PathBuf>)> = BTreeMap::new();
    let mut failed: BTreeSet<K> = BTreeSet::new();
    let mut buf = vec![MaybeUninit::<u8>::uninit(); READ_BUFFER];
    loop {
        let due = pending.values().map(|(at, _)| *at).min();
        let wake = async { Wake::Command(commands.recv().await.ok()) }
            .or(async { Wake::Readable(fd.readable().await) })
            .or(async {
                match due {
                    Some(at) => {
                        Timer::at(at).await;
                    }
                    None => future::pending::<()>().await,
                }
                Wake::Due
            })
            .await;
        match wake {
            Wake::Command(None) => break,
            Wake::Command(Some(Command::Watch(key, spec))) => {
                pending.remove(&key);
                if let Err(err) = watches.watch(fd.get_ref().as_fd(), &key, spec) {
                    if failed.insert(key.clone()) {
                        warn!("cannot watch {key:?} for changes: {err}");
                    }
                } else {
                    failed.remove(&key);
                }
            }
            Wake::Command(Some(Command::Unwatch(key))) => {
                pending.remove(&key);
                watches.unwatch(fd.get_ref().as_fd(), &key);
            }
            Wake::Readable(Err(err)) => {
                warn!("cannot wait for file changes: {err}");
                break;
            }
            Wake::Readable(Ok(())) => {
                let events = match read(fd.get_ref().as_fd(), &mut buf) {
                    Ok(events) => events,
                    Err(err) => {
                        warn!("cannot read file changes: {err}");
                        break;
                    }
                };
                let now = Instant::now();
                match watches.events(fd.get_ref().as_fd(), events) {
                    Seen::Overflow => {
                        pending.clear();
                        sink(Changed::Overflow);
                    }
                    Seen::Paths(paths) => {
                        for (key, path) in paths {
                            pending
                                .entry(key)
                                .or_insert_with(|| (now + DEBOUNCE, BTreeSet::new()))
                                .1
                                .insert(path);
                        }
                    }
                }
            }
            Wake::Due => {
                let now = Instant::now();
                let due: Vec<K> = pending
                    .iter()
                    .filter(|(_, (at, _))| *at <= now)
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in due {
                    if let Some((_, paths)) = pending.remove(&key) {
                        sink(Changed::Paths(key, paths));
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct Event {
    wd: i32,
    flags: ReadFlags,
    name: Option<Vec<u8>>,
}

/// Every event waiting.
fn read(fd: BorrowedFd<'_>, buf: &mut [MaybeUninit<u8>]) -> io::Result<Vec<Event>> {
    let mut reader = inotify::Reader::new(fd, buf);
    let mut events = Vec::new();
    loop {
        match reader.next() {
            Ok(event) => events.push(Event {
                wd: event.wd(),
                flags: event.events(),
                name: event.file_name().map(|name| name.to_bytes().to_vec()),
            }),
            Err(Errno::AGAIN | Errno::INTR) => return Ok(events),
            Err(err) => return Err(err.into()),
        }
    }
}

enum Seen<K> {
    Paths(Vec<(K, PathBuf)>),
    Overflow,
}

/// One watched directory and the keys watching it, each with whether it
/// watches the directories below too.
#[derive(Debug)]
struct Watched<K> {
    path: PathBuf,
    keys: BTreeMap<K, bool>,
}

struct Watches<K> {
    dirs: BTreeMap<i32, Watched<K>>,
    specs: BTreeMap<K, Spec>,
}

impl<K> Default for Watches<K> {
    fn default() -> Self {
        Self {
            dirs: BTreeMap::new(),
            specs: BTreeMap::new(),
        }
    }
}

fn mask() -> WatchFlags {
    WatchFlags::CREATE
        | WatchFlags::DELETE
        | WatchFlags::MOVED_FROM
        | WatchFlags::MOVED_TO
        | WatchFlags::CLOSE_WRITE
        | WatchFlags::ONLYDIR
        | WatchFlags::DONT_FOLLOW
        | WatchFlags::EXCL_UNLINK
}

impl<K: Ord + Clone> Watches<K> {
    /// On an error nothing stays watched for `key`.
    fn watch(&mut self, fd: BorrowedFd<'_>, key: &K, spec: Spec) -> io::Result<()> {
        self.unwatch(fd, key);
        let dirs = spec.dirs.clone();
        self.specs.insert(key.clone(), spec);
        for dir in dirs {
            let added = if dir.recursive {
                self.add_tree(fd, key, &dir.path)
            } else {
                self.add(fd, key, &dir.path, false)
            };
            if let Err(err) = added {
                self.unwatch(fd, key);
                return Err(err);
            }
        }
        Ok(())
    }

    fn add(&mut self, fd: BorrowedFd<'_>, key: &K, path: &Path, recursive: bool) -> io::Result<()> {
        let wd = inotify::add_watch(fd, path, mask())?;
        let watched = self.dirs.entry(wd).or_insert_with(|| Watched {
            path: path.to_path_buf(),
            keys: BTreeMap::new(),
        });
        let flag = watched.keys.entry(key.clone()).or_insert(false);
        *flag |= recursive;
        Ok(())
    }

    fn add_tree(&mut self, fd: BorrowedFd<'_>, key: &K, root: &Path) -> io::Result<()> {
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            match self.add(fd, key, &dir, true) {
                Ok(()) => {}
                Err(err) if dir != root && err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    stack.push(entry.path());
                }
            }
        }
        Ok(())
    }

    fn unwatch(&mut self, fd: BorrowedFd<'_>, key: &K) {
        self.specs.remove(key);
        self.dirs.retain(|&wd, watched| {
            watched.keys.remove(key);
            let keep = !watched.keys.is_empty();
            if !keep {
                inotify::remove_watch(fd, wd).ok();
            }
            keep
        });
    }

    fn events(&mut self, fd: BorrowedFd<'_>, events: Vec<Event>) -> Seen<K> {
        let mut paths = Vec::new();
        for event in events {
            if event.flags.contains(ReadFlags::QUEUE_OVERFLOW) {
                return Seen::Overflow;
            }
            if event.flags.contains(ReadFlags::IGNORED) {
                self.dirs.remove(&event.wd);
                continue;
            }
            let Some(watched) = self.dirs.get(&event.wd) else {
                continue;
            };
            let Some(name) = event.name else {
                continue;
            };
            let path = watched.path.join(OsStr::from_bytes(&name));
            let new_dir = event.flags.contains(ReadFlags::ISDIR)
                && event
                    .flags
                    .intersects(ReadFlags::CREATE | ReadFlags::MOVED_TO);
            let keys: Vec<(K, bool)> = watched
                .keys
                .iter()
                .map(|(key, &recursive)| (key.clone(), recursive))
                .collect();
            for (key, recursive) in keys {
                if new_dir && recursive {
                    self.add_tree(fd, &key, &path).ok();
                }
                let ignored = self
                    .specs
                    .get(&key)
                    .is_some_and(|spec| (spec.ignore)(&path));
                if !ignored {
                    paths.push((key, path.clone()));
                }
            }
        }
        Seen::Paths(paths)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::test_dir::TestDir;

    /// A watcher on a thread of its own, its changes on a channel.
    pub(crate) fn started() -> (Watcher<u32>, mpsc::Receiver<Changed<u32>>) {
        let (sender, received) = mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let sink: Sink<u32> = Arc::new(move |changed| {
            if let Ok(sender) = sender.lock() {
                sender.send(changed).ok();
            }
        });
        let (watcher, task) =
            Watcher::start(Arc::clone(&sink)).unwrap_or_else(|err| panic!("{err}"));
        thread::spawn(move || {
            smol::block_on(task);
            sink(Changed::Stopped);
        });
        (watcher, received)
    }

    fn no_lock(path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "lock")
    }

    fn spec(dirs: &[(&Path, bool)]) -> Spec {
        Spec {
            dirs: dirs
                .iter()
                .map(|(path, recursive)| Dir {
                    path: path.to_path_buf(),
                    recursive: *recursive,
                })
                .collect(),
            ignore: no_lock,
        }
    }

    const WAIT: Duration = Duration::from_secs(3);

    fn next(received: &mpsc::Receiver<Changed<u32>>) -> Option<Changed<u32>> {
        received.recv_timeout(WAIT).ok()
    }

    fn quiet(received: &mpsc::Receiver<Changed<u32>>) -> bool {
        received.recv_timeout(DEBOUNCE * 3).is_err()
    }

    /// Lets the watcher take the commands sent before.
    fn settle() {
        thread::sleep(Duration::from_millis(50));
    }

    fn write(path: &Path, text: &str) {
        fs::write(path, text).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    }

    #[test]
    fn changes_of_a_burst_come_out_once() {
        let dir = TestDir::new("watch-burst");
        let (watcher, received) = started();
        watcher.watch(1, spec(&[(dir.path(), false)]));
        settle();
        let started = Instant::now();
        write(&dir.path().join("a"), "1");
        write(&dir.path().join("b.lock"), "1");
        write(&dir.path().join("b"), "1");
        let Some(Changed::Paths(key, paths)) = next(&received) else {
            panic!("no change");
        };
        assert!(started.elapsed() >= DEBOUNCE);
        assert_eq!(key, 1);
        assert_eq!(
            paths,
            BTreeSet::from([dir.path().join("a"), dir.path().join("b")])
        );
        assert!(quiet(&received));
    }

    #[test]
    fn ignored_paths_alone_give_nothing() {
        let dir = TestDir::new("watch-ignored");
        let (watcher, received) = started();
        watcher.watch(1, spec(&[(dir.path(), false)]));
        settle();
        write(&dir.path().join("index.lock"), "1");
        fs::remove_file(dir.path().join("index.lock")).ok();
        assert!(quiet(&received));
    }

    #[test]
    fn a_rename_over_a_file_is_a_change() {
        let dir = TestDir::new("watch-rename");
        write(&dir.path().join("index"), "0");
        let (watcher, received) = started();
        watcher.watch(1, spec(&[(dir.path(), false)]));
        settle();
        write(&dir.path().join("index.lock"), "1");
        fs::rename(dir.path().join("index.lock"), dir.path().join("index"))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            next(&received),
            Some(Changed::Paths(
                1,
                BTreeSet::from([dir.path().join("index")])
            ))
        );
    }

    #[test]
    fn new_directories_below_a_recursive_one_are_watched() {
        let dir = TestDir::new("watch-tree");
        let refs = dir.path().join("refs");
        fs::create_dir_all(refs.join("heads")).unwrap_or_else(|err| panic!("{err}"));
        let (watcher, received) = started();
        watcher.watch(1, spec(&[(dir.path(), false), (&refs, true)]));
        settle();
        write(&refs.join("heads/main"), "1");
        assert_eq!(
            next(&received),
            Some(Changed::Paths(1, BTreeSet::from([refs.join("heads/main")])))
        );
        fs::create_dir_all(refs.join("heads/a/b")).unwrap_or_else(|err| panic!("{err}"));
        settle();
        assert!(matches!(next(&received), Some(Changed::Paths(1, _))));
        write(&refs.join("heads/a/b/c"), "1");
        assert_eq!(
            next(&received),
            Some(Changed::Paths(
                1,
                BTreeSet::from([refs.join("heads/a/b/c")])
            ))
        );
        write(&dir.path().join("x"), "1");
        assert_eq!(
            next(&received),
            Some(Changed::Paths(1, BTreeSet::from([dir.path().join("x")])))
        );
    }

    #[test]
    fn keys_sharing_a_directory_each_hear_of_it_until_unwatched() {
        let dir = TestDir::new("watch-shared");
        let (watcher, received) = started();
        watcher.watch(1, spec(&[(dir.path(), false)]));
        watcher.watch(2, spec(&[(dir.path(), false)]));
        settle();
        write(&dir.path().join("a"), "1");
        let mut keys = BTreeSet::new();
        for _ in 0..2 {
            if let Some(Changed::Paths(key, _)) = next(&received) {
                keys.insert(key);
            }
        }
        assert_eq!(keys, BTreeSet::from([1, 2]));
        watcher.unwatch(1);
        settle();
        write(&dir.path().join("b"), "1");
        assert!(matches!(next(&received), Some(Changed::Paths(2, _))));
        assert!(quiet(&received));
        watcher.unwatch(2);
        settle();
        write(&dir.path().join("c"), "1");
        assert!(quiet(&received));
    }

    #[test]
    fn a_missing_directory_watches_nothing_for_its_key() {
        let dir = TestDir::new("watch-missing");
        let (watcher, received) = started();
        watcher.watch(
            1,
            spec(&[(dir.path(), false), (&dir.path().join("gone"), true)]),
        );
        watcher.watch(2, spec(&[(dir.path(), false)]));
        settle();
        write(&dir.path().join("a"), "1");
        assert!(matches!(next(&received), Some(Changed::Paths(2, _))));
        assert!(quiet(&received));
    }

    #[test]
    fn dropping_the_watcher_stops_it() {
        let (watcher, received) = started();
        drop(watcher);
        assert_eq!(next(&received), Some(Changed::Stopped));
    }
}
