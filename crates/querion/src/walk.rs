//! The file picker's jobs: the files under the project root, listed on a
//! worker in batches, and rankings of a picker's items.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use log::debug;
use querion_editor::{Items, Narrow, PickerId, PickerKind, RANK_CAP, Ranked, picker};

/// Files listed at most for one picker.
pub(crate) const FILE_CAP: usize = 200_000;
pub(crate) const BATCH: usize = 4096;
pub(crate) const BATCH_TIME: Duration = Duration::from_millis(50);

/// The nearest ancestor of `dir`, itself included, holding `.git`; else
/// `dir`.
pub(crate) fn project_root(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(dir)
        .to_path_buf()
}

/// One listing the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct Walk {
    pub(crate) picker: PickerId,
    pub(crate) root: PathBuf,
    pub(crate) cap: usize,
    pub(crate) batch: usize,
    /// Whether git's global excludes file applies; off in tests, which
    /// must not see the host's.
    pub(crate) global: bool,
}

/// Part of a listing: labels relative to the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Listed {
    /// More follow.
    Batch {
        picker: PickerId,
        labels: Vec<String>,
    },
    /// The last labels; `capped` when the walk stopped at the cap.
    Done {
        picker: PickerId,
        labels: Vec<String>,
        capped: bool,
    },
    Failed {
        picker: PickerId,
        message: String,
    },
}

impl Walk {
    pub(crate) const fn new(picker: PickerId, root: PathBuf) -> Self {
        Self {
            picker,
            root,
            cap: FILE_CAP,
            batch: BATCH,
            global: true,
        }
    }

    /// Lists the files under the root as `.gitignore`, `.ignore`, git's
    /// exclude files and the ignore files of parent directories allow,
    /// hidden ones left out, symlinked directories not followed, each
    /// directory in file name order. Batches go to `deliver` every
    /// `batch` labels or `BATCH_TIME`; the rest is returned. Unreadable
    /// directories are skipped; `stop` ends the walk early.
    pub(crate) fn run(&self, stop: &AtomicBool, mut deliver: impl FnMut(Listed)) -> Listed {
        if let Err(err) = fs::read_dir(&self.root) {
            return self.failed(err.to_string());
        }
        let walker = WalkBuilder::new(&self.root)
            .standard_filters(true)
            .git_global(self.global)
            .follow_links(false)
            .sort_by_file_name(Ord::cmp)
            .build();
        let mut labels = Vec::new();
        let mut count = 0;
        let mut sent = Instant::now();
        for entry in walker {
            if stop.load(Ordering::Relaxed) {
                return self.done(Vec::new(), false);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    debug!("file picker: {err}");
                    continue;
                }
            };
            let is_file = entry.file_type().is_some_and(|kind| {
                kind.is_file() || (kind.is_symlink() && entry.path().is_file())
            });
            if !is_file {
                continue;
            }
            let Some(label) = entry
                .path()
                .strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
            else {
                debug!("file picker: skipping {}", entry.path().display());
                continue;
            };
            if count == self.cap {
                return self.done(labels, true);
            }
            count += 1;
            labels.push(label.to_owned());
            if labels.len() >= self.batch || sent.elapsed() >= BATCH_TIME {
                deliver(Listed::Batch {
                    picker: self.picker,
                    labels: std::mem::take(&mut labels),
                });
                sent = Instant::now();
            }
        }
        self.done(labels, false)
    }

    const fn done(&self, labels: Vec<String>, capped: bool) -> Listed {
        Listed::Done {
            picker: self.picker,
            labels,
            capped,
        }
    }

    pub(crate) const fn failed(&self, message: String) -> Listed {
        Listed::Failed {
            picker: self.picker,
            message,
        }
    }
}

/// One ranking the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct RankJob {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) kind: PickerKind,
    pub(crate) items: Items,
    pub(crate) narrow: Option<Narrow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RankDone {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) ranked: Option<Ranked>,
}

impl RankJob {
    pub(crate) fn run(self) -> RankDone {
        let ranked = picker::rank_after(
            &self.items,
            &self.query,
            &self.kind,
            RANK_CAP,
            self.narrow.as_ref(),
        );
        self.done(Some(ranked))
    }

    /// `None` when the ranking failed.
    pub(crate) const fn done(&self, ranked: Option<Ranked>) -> RankDone {
        RankDone {
            picker: self.picker,
            generation: self.generation,
            ranked,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Instant;

    use querion_editor::{Editor, Request};

    use super::*;
    use crate::test_dir::TestDir;

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
    }

    /// An editor's file picker on `root` and its walk.
    fn walk_of(editor: &mut Editor, root: &Path) -> Walk {
        editor.set_directories(root.to_path_buf(), root.to_path_buf());
        editor
            .run(
                "file_picker",
                querion_editor::Invocation::new(Instant::now()),
            )
            .unwrap_or_else(|err| panic!("{err}"));
        let walk = editor
            .take_requests()
            .into_iter()
            .find_map(|request| match request {
                Request::ListFiles { picker, root } => Some(Walk::new(picker, root)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no ListFiles"));
        Walk {
            global: false,
            ..walk
        }
    }

    /// Every label, batches first, and the batches' sizes.
    fn list(walk: &Walk) -> (Vec<String>, Vec<usize>, Listed) {
        let mut labels = Vec::new();
        let mut sizes = Vec::new();
        let last = walk.run(&AtomicBool::new(false), |batch| {
            let Listed::Batch { labels: got, .. } = batch else {
                panic!("{batch:?}");
            };
            sizes.push(got.len());
            labels.extend(got);
        });
        if let Listed::Done { labels: got, .. } = &last {
            labels.extend(got.iter().cloned());
        }
        (labels, sizes, last)
    }

    fn tree() -> TestDir {
        let dir = TestDir::new("walk");
        let root = dir.path();
        fs::create_dir(root.join(".git")).unwrap_or_else(|err| panic!("{err}"));
        write(root, ".gitignore", "*.log\ntarget/\n!keep.log\n");
        write(root, "b.rs", "");
        write(root, "a.rs", "");
        write(root, "x.log", "");
        write(root, "keep.log", "");
        write(root, "target/out", "");
        write(root, ".hidden", "");
        write(root, "src/z.rs", "");
        write(root, "src/.gitignore", "gen.rs\n");
        write(root, "src/gen.rs", "");
        write(root, "src/m/n.rs", "");
        write(root, "elsewhere/inside.rs", "");
        symlink(root.join("elsewhere"), root.join("linked")).unwrap_or_else(|err| panic!("{err}"));
        symlink(root.join("a.rs"), root.join("c.rs")).unwrap_or_else(|err| panic!("{err}"));
        dir
    }

    #[test]
    fn lists_files_as_git_would_in_name_order() {
        let dir = tree();
        let walk = walk_of(&mut Editor::with_builtin_commands(), dir.path());
        let (labels, _, last) = list(&walk);
        assert_eq!(
            labels,
            [
                "a.rs",
                "b.rs",
                "c.rs",
                "elsewhere/inside.rs",
                "keep.log",
                "src/m/n.rs",
                "src/z.rs",
            ]
        );
        assert!(matches!(last, Listed::Done { capped: false, .. }));
    }

    #[test]
    fn batches_go_out_as_they_fill_and_the_editor_takes_them() {
        let dir = tree();
        let mut editor = Editor::with_builtin_commands();
        let walk = Walk {
            batch: 3,
            ..walk_of(&mut editor, dir.path())
        };
        let stop = AtomicBool::new(false);
        let mut batches = Vec::new();
        let last = walk.run(&stop, |batch| batches.push(batch));
        let sizes: Vec<usize> = batches
            .iter()
            .map(|batch| match batch {
                Listed::Batch { labels, .. } => labels.len(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(sizes.iter().all(|&n| n <= 3), "{sizes:?}");
        for batch in batches.into_iter().chain([last]) {
            match batch {
                Listed::Batch { picker, labels } => {
                    assert!(editor.picker_items(picker, labels, false));
                }
                Listed::Done { picker, labels, .. } => {
                    assert!(editor.picker_items(picker, labels, true));
                }
                Listed::Failed { .. } => panic!("failed"),
            }
        }
        let picker = editor.picker().unwrap_or_else(|| panic!("closed"));
        assert_eq!(picker.items().len(), 7);
        assert!(!picker.walking());
        let target = picker.items().get(6).map(|item| item.target.clone());
        assert_eq!(
            target,
            Some(querion_editor::Target::Path(dir.path().join("src/z.rs")))
        );
    }

    #[test]
    fn the_cap_ends_the_walk() {
        let dir = tree();
        let walk = Walk {
            cap: 2,
            ..walk_of(&mut Editor::with_builtin_commands(), dir.path())
        };
        let (labels, _, last) = list(&walk);
        assert_eq!(labels, ["a.rs", "b.rs"]);
        assert!(matches!(last, Listed::Done { capped: true, .. }));
        let exact = Walk { cap: 7, ..walk };
        assert!(matches!(list(&exact).2, Listed::Done { capped: false, .. }));
    }

    #[test]
    fn the_stop_flag_ends_the_walk_early() {
        let dir = tree();
        let walk = Walk {
            batch: 1,
            ..walk_of(&mut Editor::with_builtin_commands(), dir.path())
        };
        let stop = AtomicBool::new(false);
        let mut seen = 0;
        let last = walk.run(&stop, |_| {
            seen += 1;
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(seen, 1);
        assert!(
            matches!(last, Listed::Done { ref labels, capped: false, .. } if labels.is_empty())
        );
    }

    #[test]
    fn unreadable_directories_are_skipped_and_a_missing_root_fails() {
        let dir = tree();
        let locked = dir.path().join("src/m");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))
            .unwrap_or_else(|err| panic!("{err}"));
        let walk = walk_of(&mut Editor::with_builtin_commands(), dir.path());
        let (labels, _, _) = list(&walk);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(labels.contains(&"src/z.rs".to_owned()));
        assert!(!labels.contains(&"src/m/n.rs".to_owned()));
        let gone = Walk {
            root: dir.path().join("missing"),
            ..walk
        };
        assert!(matches!(
            gone.run(&AtomicBool::new(false), |_| {}),
            Listed::Failed { .. }
        ));
    }

    #[test]
    fn the_root_is_the_nearest_git_ancestor() {
        let dir = TestDir::new("root");
        let repo = dir.path().join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap_or_else(|err| panic!("{err}"));
        fs::create_dir_all(repo.join("a/b")).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(project_root(&repo.join("a/b")), repo);
        assert_eq!(project_root(&repo), repo);
        let loose = dir.path().join("loose");
        fs::create_dir_all(&loose).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(project_root(&loose), loose);
    }

    #[test]
    fn a_rank_job_answers_for_its_generation() {
        let items: Items = ["a.rs", "b.rs"]
            .into_iter()
            .map(|label| {
                querion_editor::Item::new(
                    [querion_editor::Cell::matched(label)],
                    querion_editor::Target::Path(PathBuf::from(label)),
                )
            })
            .collect();
        let mut editor = Editor::with_builtin_commands();
        editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
        editor
            .run(
                "file_picker",
                querion_editor::Invocation::new(Instant::now()),
            )
            .unwrap_or_else(|err| panic!("{err}"));
        let picker = editor.picker().map(querion_editor::Picker::id);
        let picker = picker.unwrap_or_else(|| panic!("closed"));
        let job = RankJob {
            picker,
            generation: 4,
            query: "b".to_owned(),
            kind: PickerKind::Buffers,
            items,
            narrow: None,
        };
        let done = job.clone().run();
        assert_eq!((done.picker, done.generation), (picker, 4));
        assert_eq!(done.ranked.map(|ranked| ranked.total), Some(1));
        assert_eq!(job.done(None).ranked, None);
    }
}
