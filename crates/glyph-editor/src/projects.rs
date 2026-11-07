//! The projects Glyph worked in, newest first, shared by every run
//! through one file the binary writes as JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::editor::Editor;
use crate::path_text;
use crate::session::SESSION_VERSION;

/// Projects kept at most.
pub const RECENT_PROJECTS: usize = 50;

/// The saved list: newest first, each root once, at most
/// `RECENT_PROJECTS`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RecentProjects {
    pub version: u32,
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Project {
    #[serde(with = "path_text::serde")]
    pub root: PathBuf,
    /// Unix seconds.
    pub last_used: u64,
}

impl Default for RecentProjects {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            projects: Vec::new(),
        }
    }
}

impl RecentProjects {
    /// Puts `root` first, used at `now`; when another root's time is not
    /// older, one second past it, so the order survives a merge however
    /// the clock moved.
    pub fn touch(&mut self, root: PathBuf, now: u64) {
        let last_used = match self.projects.first() {
            Some(first) if first.root == root => now.max(first.last_used),
            Some(first) if now <= first.last_used => first.last_used.saturating_add(1),
            _ => now,
        };
        self.projects.retain(|project| project.root != root);
        self.projects.insert(0, Project { root, last_used });
        self.projects.truncate(RECENT_PROJECTS);
    }

    /// Both lists as one: each root once with its newer time, newest
    /// first, ties by root, the oldest cut past the cap. The same
    /// whichever side is which, and merging the result again gives the
    /// same.
    #[must_use]
    pub fn merge(&self, other: &Self) -> Self {
        let mut times: BTreeMap<&Path, u64> = BTreeMap::new();
        for project in self.projects.iter().chain(&other.projects) {
            let time = times.entry(&project.root).or_default();
            *time = (*time).max(project.last_used);
        }
        let mut projects: Vec<Project> = times
            .into_iter()
            .map(|(root, last_used)| Project {
                root: root.to_path_buf(),
                last_used,
            })
            .collect();
        projects.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.root.cmp(&b.root)));
        projects.truncate(RECENT_PROJECTS);
        Self {
            version: SESSION_VERSION,
            projects,
        }
    }

    /// The roots, newest first, without `current` and those `shown`
    /// refuses.
    pub fn listed<'a>(
        &'a self,
        current: &'a Path,
        shown: impl Fn(&Path) -> bool + 'a,
    ) -> impl Iterator<Item = &'a Path> + 'a {
        self.projects
            .iter()
            .map(|project| project.root.as_path())
            .filter(move |root| *root != current && shown(root))
    }
}

/// This run's list and the roots it dropped, each with the time it had
/// then.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunProjects {
    pub projects: RecentProjects,
    pub forgotten: BTreeMap<PathBuf, u64>,
}

impl RunProjects {
    /// Takes `root` off the list. Another run's entry for it stays off
    /// unless that run used it later.
    pub fn forget(&mut self, root: &Path) {
        let Some(n) = self.projects.projects.iter().position(|p| p.root == root) else {
            return;
        };
        let project = self.projects.projects.remove(n);
        let time = self.forgotten.entry(project.root).or_default();
        *time = (*time).max(project.last_used);
    }

    /// What to write over `file`, the list another run may have written
    /// meanwhile: both merged, without the file's roots this run dropped
    /// that were not used since.
    #[must_use]
    pub fn merge(&self, file: Option<&RecentProjects>) -> RecentProjects {
        let Some(file) = file else {
            return self.projects.merge(&RecentProjects::default());
        };
        let kept = RecentProjects {
            version: SESSION_VERSION,
            projects: file
                .projects
                .iter()
                .filter(|project| {
                    self.forgotten
                        .get(&project.root)
                        .is_none_or(|&dropped| project.last_used > dropped)
                })
                .cloned()
                .collect(),
        };
        self.projects.merge(&kept)
    }
}

impl Editor {
    /// Takes the list read at start; the `hidden` roots, gone then, stay
    /// out of the picker.
    pub fn seed_projects(&mut self, projects: &RecentProjects, hidden: BTreeSet<PathBuf>) {
        self.projects.projects = projects.merge(&RecentProjects::default());
        self.hidden_projects = hidden;
    }

    /// A document of the project at `root` opened at `now`, Unix seconds.
    pub fn touch_project(&mut self, root: PathBuf, now: u64) {
        self.hidden_projects.remove(&root);
        self.projects.projects.touch(root, now);
    }

    /// The project chosen is no directory any more: said, and dropped.
    pub fn project_gone(&mut self, root: &Path) {
        self.set_message(format!("{} no longer exists", self.root_label(root)));
        self.projects.forget(root);
    }

    #[must_use]
    pub fn projects_state(&self) -> RunProjects {
        self.projects.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use proptest::prelude::*;

    use super::*;

    fn list(entries: &[(&str, u64)]) -> RecentProjects {
        RecentProjects {
            version: SESSION_VERSION,
            projects: entries
                .iter()
                .map(|&(root, last_used)| Project {
                    root: PathBuf::from(root),
                    last_used,
                })
                .collect(),
        }
    }

    fn roots(projects: &RecentProjects) -> Vec<(String, u64)> {
        projects
            .projects
            .iter()
            .map(|p| (p.root.display().to_string(), p.last_used))
            .collect()
    }

    fn pairs(entries: &[(&str, u64)]) -> Vec<(String, u64)> {
        entries.iter().map(|&(r, t)| (r.to_owned(), t)).collect()
    }

    #[test]
    fn touch_moves_a_root_first_with_the_new_time() {
        let mut projects = list(&[("/b", 20), ("/a", 10)]);
        projects.touch(PathBuf::from("/a"), 30);
        assert_eq!(roots(&projects), pairs(&[("/a", 30), ("/b", 20)]));
        projects.touch(PathBuf::from("/a"), 25);
        assert_eq!(roots(&projects), pairs(&[("/a", 30), ("/b", 20)]));
        projects.touch(PathBuf::from("/c"), 5);
        assert_eq!(
            roots(&projects),
            pairs(&[("/c", 31), ("/a", 30), ("/b", 20)])
        );
    }

    #[test]
    fn the_cap_drops_the_oldest() {
        let mut projects = RecentProjects::default();
        for n in 0..=RECENT_PROJECTS as u64 {
            projects.touch(PathBuf::from(format!("/p{n}")), n);
        }
        assert_eq!(projects.projects.len(), RECENT_PROJECTS);
        assert_eq!(projects.projects[0].root, PathBuf::from("/p50"));
        assert!(!projects.projects.iter().any(|p| p.root == Path::new("/p0")));
        let wide = list(&[("/x", 100)]).merge(&projects);
        assert_eq!(wide.projects.len(), RECENT_PROJECTS);
        assert_eq!(wide.projects[0].root, PathBuf::from("/x"));
        assert!(!wide.projects.iter().any(|p| p.root == Path::new("/p1")));
    }

    #[test]
    fn disjoint_lists_interleave_by_time() {
        let merged = list(&[("/a", 30), ("/c", 10)]).merge(&list(&[("/b", 20)]));
        assert_eq!(roots(&merged), pairs(&[("/a", 30), ("/b", 20), ("/c", 10)]));
    }

    #[test]
    fn the_newer_time_wins_on_either_side() {
        let here = list(&[("/a", 30), ("/b", 5)]);
        let there = list(&[("/b", 40), ("/a", 1)]);
        let expected = pairs(&[("/b", 40), ("/a", 30)]);
        assert_eq!(roots(&here.merge(&there)), expected);
        assert_eq!(roots(&there.merge(&here)), expected);
    }

    #[test]
    fn listed_leaves_out_the_current_and_the_hidden() {
        let projects = list(&[("/a", 3), ("/b", 2), ("/c", 1)]);
        let shown: Vec<&Path> = projects
            .listed(Path::new("/a"), |root| root != Path::new("/c"))
            .collect();
        assert_eq!(shown, [Path::new("/b")]);
    }

    #[test]
    fn a_forgotten_root_stays_off_unless_used_later() {
        let mut run = RunProjects {
            projects: list(&[("/a", 10), ("/b", 5)]),
            forgotten: BTreeMap::new(),
        };
        run.forget(Path::new("/a"));
        run.forget(Path::new("/none"));
        assert_eq!(roots(&run.projects), pairs(&[("/b", 5)]));
        let file = list(&[("/a", 10), ("/c", 7)]);
        assert_eq!(
            roots(&run.merge(Some(&file))),
            pairs(&[("/c", 7), ("/b", 5)])
        );
        let later = list(&[("/a", 11)]);
        assert_eq!(
            roots(&run.merge(Some(&later))),
            pairs(&[("/a", 11), ("/b", 5)])
        );
        assert_eq!(roots(&run.merge(None)), pairs(&[("/b", 5)]));
    }

    #[test]
    fn the_saved_form_round_trips_and_keeps_any_root() {
        let mut projects = list(&[("/a b/%", 1)]);
        projects.projects.push(Project {
            root: PathBuf::from(OsString::from_vec(b"/t/\xff".to_vec())),
            last_used: 0,
        });
        let json = serde_json::to_string(&projects).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            json,
            r#"{"version":1,"projects":[{"root":"/a b/%25","last-used":1},{"root":"/t/%FF","last-used":0}]}"#
        );
        let back: RecentProjects =
            serde_json::from_str(&json).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(back, projects);
    }

    #[test]
    fn wrong_shapes_are_refused() {
        for bad in [
            r#"{"version":1}"#,
            r#"{"version":1,"projects":[{"root":"/a"}]}"#,
            r#"{"version":1,"projects":[{"root":"","last-used":1}]}"#,
            r#"{"version":1,"projects":[],"extra":0}"#,
            r#"{"version":1,"projects":{}}"#,
        ] {
            assert!(
                serde_json::from_str::<RecentProjects>(bad).is_err(),
                "{bad}"
            );
        }
    }

    fn entries() -> impl Strategy<Value = RecentProjects> {
        prop::collection::vec(("/[a-h]{1,2}", 0..20u64), 0..80).prop_map(|entries| RecentProjects {
            version: SESSION_VERSION,
            projects: entries
                .into_iter()
                .map(|(root, last_used)| Project {
                    root: PathBuf::from(root),
                    last_used,
                })
                .collect(),
        })
    }

    proptest! {
        #[test]
        fn merging_is_unique_capped_sorted_idempotent_and_symmetric(
            a in entries(),
            b in entries(),
        ) {
            let merged = a.merge(&b);
            prop_assert!(merged.projects.len() <= RECENT_PROJECTS);
            let unique: BTreeSet<&Path> =
                merged.projects.iter().map(|p| p.root.as_path()).collect();
            prop_assert_eq!(unique.len(), merged.projects.len());
            prop_assert!(merged
                .projects
                .windows(2)
                .all(|pair| pair[0].last_used >= pair[1].last_used));
            prop_assert_eq!(&merged.merge(&merged), &merged);
            prop_assert_eq!(&merged.merge(&b), &merged);
            prop_assert_eq!(b.merge(&a), merged);
        }
    }
}
