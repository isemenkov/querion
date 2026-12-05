//! The projects Querion worked in, newest first, shared by every run
//! through one file the binary writes as JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::editor::Editor;
use crate::path_text;
use crate::session::SESSION_VERSION;

/// Projects kept at most.
pub const RECENT_PROJECTS: usize = 50;

/// Where a project is: its root on this machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectAt {
    pub root: PathBuf,
}

impl ProjectAt {
    #[must_use]
    pub const fn local(root: PathBuf) -> Self {
        Self { root }
    }
}

/// The saved list: newest first, each project once, at most
/// `RECENT_PROJECTS`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RecentProjects {
    pub version: u32,
    #[serde(deserialize_with = "local_projects")]
    pub projects: Vec<Project>,
}

/// The saved projects but those on ssh hosts, which older versions
/// listed.
fn local_projects<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Project>, D::Error> {
    let saved = Vec::<SavedProject>::deserialize(from)?;
    Ok(saved
        .into_iter()
        .filter(|saved| saved.target.is_none())
        .map(Project::from)
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedProject", into = "SavedProject")]
pub struct Project {
    pub at: ProjectAt,
    /// Unix seconds.
    pub last_used: u64,
}

/// A project as written; `target`, the ssh host of a project older
/// versions opened there, is read only to leave the project out.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct SavedProject {
    #[serde(with = "path_text::serde")]
    root: PathBuf,
    #[serde(default, skip_serializing)]
    target: Option<String>,
    last_used: u64,
}

impl From<SavedProject> for Project {
    fn from(saved: SavedProject) -> Self {
        Self {
            at: ProjectAt { root: saved.root },
            last_used: saved.last_used,
        }
    }
}

impl From<Project> for SavedProject {
    fn from(project: Project) -> Self {
        Self {
            root: project.at.root,
            target: None,
            last_used: project.last_used,
        }
    }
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
    /// Puts `at` first, used at `now`; when another project's time is not
    /// older, one second past it, so the order survives a merge however
    /// the clock moved.
    pub fn touch(&mut self, at: ProjectAt, now: u64) {
        let last_used = match self.projects.first() {
            Some(first) if first.at == at => now.max(first.last_used),
            Some(first) if now <= first.last_used => first.last_used.saturating_add(1),
            _ => now,
        };
        self.projects.retain(|project| project.at != at);
        self.projects.insert(0, Project { at, last_used });
        self.projects.truncate(RECENT_PROJECTS);
    }

    /// Both lists as one: each project once with its newer time, newest
    /// first, ties by place, the oldest cut past the cap. The same
    /// whichever side is which, and merging the result again gives the
    /// same.
    #[must_use]
    pub fn merge(&self, other: &Self) -> Self {
        let mut times: BTreeMap<&ProjectAt, u64> = BTreeMap::new();
        for project in self.projects.iter().chain(&other.projects) {
            let time = times.entry(&project.at).or_default();
            *time = (*time).max(project.last_used);
        }
        let mut projects: Vec<Project> = times
            .into_iter()
            .map(|(at, last_used)| Project {
                at: at.clone(),
                last_used,
            })
            .collect();
        projects.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.at.cmp(&b.at)));
        projects.truncate(RECENT_PROJECTS);
        Self {
            version: SESSION_VERSION,
            projects,
        }
    }

    /// The projects, newest first, without `current` and those `shown`
    /// refuses.
    pub fn listed<'a>(
        &'a self,
        current: &'a ProjectAt,
        shown: impl Fn(&ProjectAt) -> bool + 'a,
    ) -> impl Iterator<Item = &'a ProjectAt> + 'a {
        self.projects
            .iter()
            .map(|project| &project.at)
            .filter(move |at| *at != current && shown(at))
    }
}

/// This run's list and the projects it dropped, each with the time it
/// had then.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunProjects {
    pub projects: RecentProjects,
    pub forgotten: BTreeMap<ProjectAt, u64>,
}

impl RunProjects {
    /// Takes `at` off the list. Another run's entry for it stays off
    /// unless that run used it later.
    pub fn forget(&mut self, at: &ProjectAt) {
        let Some(n) = self.projects.projects.iter().position(|p| p.at == *at) else {
            return;
        };
        let project = self.projects.projects.remove(n);
        let time = self.forgotten.entry(project.at).or_default();
        *time = (*time).max(project.last_used);
    }

    /// What to write over `file`, the list another run may have written
    /// meanwhile: both merged, without the file's projects this run
    /// dropped that were not used since.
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
                        .get(&project.at)
                        .is_none_or(|&dropped| project.last_used > dropped)
                })
                .cloned()
                .collect(),
        };
        self.projects.merge(&kept)
    }
}

impl Editor {
    /// Takes the list read at start; the `hidden` projects, gone then,
    /// stay out of the picker.
    pub fn seed_projects(&mut self, projects: &RecentProjects, hidden: BTreeSet<ProjectAt>) {
        self.projects.projects = projects.merge(&RecentProjects::default());
        self.hidden_projects = hidden;
    }

    /// A document of the project `at` opened at `now`, Unix seconds.
    pub fn touch_project(&mut self, at: ProjectAt, now: u64) {
        self.hidden_projects.remove(&at);
        self.projects.projects.touch(at, now);
    }

    /// The project chosen is no directory any more: said, and dropped.
    pub fn project_gone(&mut self, at: &ProjectAt) {
        self.set_message(format!("{} no longer exists", self.project_label(at)));
        self.projects.forget(at);
    }

    /// Where this Querion's project is.
    #[must_use]
    pub fn current_project_at(&self) -> ProjectAt {
        ProjectAt::local(self.project_root.clone())
    }

    /// The recent projects the picker and the dashboard list, newest
    /// first: not this Querion's own and not one gone when the list was read.
    pub(crate) fn shown_projects(&self) -> Vec<ProjectAt> {
        let current = self.current_project_at();
        self.projects
            .projects
            .listed(&current, |at| !self.hidden_projects.contains(at))
            .cloned()
            .collect()
    }

    /// A project as listed: its root as `root_label` shows it.
    #[must_use]
    pub fn project_label(&self, at: &ProjectAt) -> String {
        self.root_label(&at.root)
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
                    at: local(root),
                    last_used,
                })
                .collect(),
        }
    }

    fn local(root: &str) -> ProjectAt {
        ProjectAt::local(PathBuf::from(root))
    }

    fn roots(projects: &RecentProjects) -> Vec<(String, u64)> {
        projects
            .projects
            .iter()
            .map(|p| (p.at.root.display().to_string(), p.last_used))
            .collect()
    }

    fn pairs(entries: &[(&str, u64)]) -> Vec<(String, u64)> {
        entries.iter().map(|&(r, t)| (r.to_owned(), t)).collect()
    }

    #[test]
    fn touch_moves_a_root_first_with_the_new_time() {
        let mut projects = list(&[("/b", 20), ("/a", 10)]);
        projects.touch(local("/a"), 30);
        assert_eq!(roots(&projects), pairs(&[("/a", 30), ("/b", 20)]));
        projects.touch(local("/a"), 25);
        assert_eq!(roots(&projects), pairs(&[("/a", 30), ("/b", 20)]));
        projects.touch(local("/c"), 5);
        assert_eq!(
            roots(&projects),
            pairs(&[("/c", 31), ("/a", 30), ("/b", 20)])
        );
    }

    #[test]
    fn the_cap_drops_the_oldest() {
        let mut projects = RecentProjects::default();
        for n in 0..=RECENT_PROJECTS as u64 {
            projects.touch(local(&format!("/p{n}")), n);
        }
        assert_eq!(projects.projects.len(), RECENT_PROJECTS);
        assert_eq!(projects.projects[0].at, local("/p50"));
        assert!(!projects.projects.iter().any(|p| p.at == local("/p0")));
        let wide = list(&[("/x", 100)]).merge(&projects);
        assert_eq!(wide.projects.len(), RECENT_PROJECTS);
        assert_eq!(wide.projects[0].at, local("/x"));
        assert!(!wide.projects.iter().any(|p| p.at == local("/p1")));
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
        let current = local("/a");
        let shown: Vec<&ProjectAt> = projects.listed(&current, |at| *at != local("/c")).collect();
        assert_eq!(shown, [&local("/b")]);
    }

    #[test]
    fn a_forgotten_root_stays_off_unless_used_later() {
        let mut run = RunProjects {
            projects: list(&[("/a", 10), ("/b", 5)]),
            forgotten: BTreeMap::new(),
        };
        run.forget(&local("/a"));
        run.forget(&local("/none"));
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
            at: ProjectAt::local(PathBuf::from(OsString::from_vec(b"/t/\xff".to_vec()))),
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
    fn projects_on_ssh_hosts_are_left_out_when_read() {
        let back: RecentProjects = serde_json::from_str(
            r#"{"version":1,"projects":[{"root":"/a","last-used":2},{"root":"/srv/app","target":"ssh://me@box:2222","last-used":1}]}"#,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(back, list(&[("/a", 2)]));
        let json = serde_json::to_string(&back).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            json,
            r#"{"version":1,"projects":[{"root":"/a","last-used":2}]}"#
        );
    }

    #[test]
    fn wrong_shapes_are_refused() {
        for bad in [
            r#"{"version":1}"#,
            r#"{"version":1,"projects":[{"root":"/a"}]}"#,
            r#"{"version":1,"projects":[{"root":"","last-used":1}]}"#,
            r#"{"version":1,"projects":[],"extra":0}"#,
            r#"{"version":1,"projects":[{"root":"/a","last-used":1,"host":"b"}]}"#,
            r#"{"version":1,"projects":[{"root":"/a","last-used":1,"target":1}]}"#,
            r#"{"version":1,"projects":{}}"#,
        ] {
            assert!(
                serde_json::from_str::<RecentProjects>(bad).is_err(),
                "{bad}"
            );
        }
    }

    fn entries() -> impl Strategy<Value = RecentProjects> {
        prop::collection::vec(("/[a-h]{1,3}", 0..20u64), 0..80).prop_map(|entries| RecentProjects {
            version: SESSION_VERSION,
            projects: entries
                .into_iter()
                .map(|(root, last_used)| Project {
                    at: ProjectAt::local(PathBuf::from(root)),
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
            let unique: BTreeSet<&ProjectAt> =
                merged.projects.iter().map(|p| &p.at).collect();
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
