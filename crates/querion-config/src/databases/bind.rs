use std::path::{Path, PathBuf};

/// Entries a connection's `projects` has at most.
pub const PROJECTS_MAX: usize = 64;

/// One entry of a connection's `projects`: it covers the projects at or
/// below its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    /// As written in the file.
    pub written: String,
    /// The path with `~` expanded, once the home is known.
    pub path: Option<PathBuf>,
    /// The directory's real path, while it exists.
    pub canonical: Option<PathBuf>,
}

/// The project a Querion works in.
#[derive(Debug, Clone, Copy)]
pub struct Here<'a> {
    pub root: &'a Path,
    /// The home directory, once known.
    pub home: Option<&'a Path>,
}

/// How a connection stands to the project a Querion works in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Belongs {
    /// One of its entries covers the project.
    Project,
    /// It has no `projects`: it serves every project.
    Shared,
    /// It is bound to other projects or to none.
    Other,
}

impl ProjectEntry {
    /// An entry of `projects` as written.
    ///
    /// # Errors
    ///
    /// Why it is no entry, to follow the value.
    pub(super) fn parse(written: &str) -> Result<Self, String> {
        if written.chars().any(char::is_control) {
            return Err("has a control character".to_owned());
        }
        let path = if written.starts_with("ssh://") {
            return Err("is an ssh:// target; only local directories can be bound".to_owned());
        } else if written.starts_with('/') {
            Some(PathBuf::from(written))
        } else if written == "~" || written.starts_with("~/") {
            None
        } else {
            return Err("is not a directory from / or ~/".to_owned());
        };
        Ok(Self {
            written: written.to_owned(),
            path,
            canonical: None,
        })
    }

    /// Expands `~` with `home` and takes the real path `canonical` gives.
    pub(super) fn resolve(
        &mut self,
        home: Option<&Path>,
        canonical: &dyn Fn(&Path) -> Option<PathBuf>,
    ) {
        if let Some(rest) = self.written.strip_prefix('~') {
            self.path = home.map(|home| home.join(rest.trim_start_matches('/')));
        }
        self.canonical = self.path.as_deref().and_then(canonical);
    }

    /// Whether it covers the project `here`: the root at or below its
    /// directory, whole components compared.
    #[must_use]
    pub fn covers(&self, here: &Here<'_>) -> bool {
        [&self.path, &self.canonical]
            .into_iter()
            .flatten()
            .any(|dir| here.root.starts_with(dir))
    }
}

/// How `projects` stands to `here`, `None` without a project.
pub(super) fn belongs(projects: Option<&[ProjectEntry]>, here: Option<&Here<'_>>) -> Belongs {
    match projects {
        None => Belongs::Shared,
        Some(entries) => {
            let covered = here.is_some_and(|here| entries.iter().any(|entry| entry.covers(here)));
            if covered {
                Belongs::Project
            } else {
                Belongs::Other
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(written: &str) -> ProjectEntry {
        ProjectEntry::parse(written).unwrap_or_else(|err| panic!("{written}: {err}"))
    }

    fn resolved(written: &str, real: &[(&str, &str)]) -> ProjectEntry {
        let mut entry = entry(written);
        let real: Vec<(PathBuf, PathBuf)> = real
            .iter()
            .map(|(from, to)| (PathBuf::from(from), PathBuf::from(to)))
            .collect();
        entry.resolve(Some(Path::new("/home/me")), &|path| {
            real.iter()
                .find(|(from, _)| from == path)
                .map(|(_, to)| to.clone())
        });
        entry
    }

    fn local(root: &str) -> Here<'_> {
        Here {
            root: Path::new(root),
            home: Some(Path::new("/home/me")),
        }
    }

    #[test]
    fn a_directory_covers_itself_and_below_by_whole_components() {
        let shop = resolved("/code/shop", &[("/code/shop", "/code/shop")]);
        assert!(shop.covers(&local("/code/shop")));
        assert!(shop.covers(&local("/code/shop/api")));
        assert!(!shop.covers(&local("/code/shop2")));
        assert!(!shop.covers(&local("/code")));
        let slash = resolved("/code/shop/", &[]);
        assert!(slash.covers(&local("/code/shop")));
    }

    #[test]
    fn the_home_and_real_paths_are_followed() {
        let home = resolved("~/code/shop", &[]);
        assert!(home.covers(&local("/home/me/code/shop")));
        assert!(!home.covers(&local("/home/you/code/shop")));
        let all = resolved("~", &[]);
        assert!(all.covers(&local("/home/me/x")));
        let link = resolved("~/link", &[("/home/me/link", "/data/shop")]);
        assert!(link.covers(&local("/data/shop")));
        assert!(link.covers(&local("/home/me/link/sub")));
        let mut unknown = entry("~/code");
        unknown.resolve(None, &|_| None);
        assert!(!unknown.covers(&local("/home/me/code")));
    }

    #[test]
    fn a_gone_directory_stays_and_covers_nothing_else() {
        let gone = resolved("/gone/shop", &[]);
        assert_eq!(gone.written, "/gone/shop");
        assert!(!gone.covers(&local("/code/shop")));
    }

    #[test]
    fn bad_entries_say_why() {
        for (written, why) in [
            ("code/shop", "is not a directory from / or ~/"),
            ("~me/shop", "is not a directory from / or ~/"),
            ("", "is not a directory from / or ~/"),
            ("/a\nb", "has a control character"),
            (
                "ssh://deploy@example.com/srv/shop",
                "is an ssh:// target; only local directories can be bound",
            ),
        ] {
            assert_eq!(
                ProjectEntry::parse(written).map(|_| ()),
                Err(why.to_owned()),
                "{written}"
            );
        }
    }

    #[test]
    fn no_key_is_shared_and_an_empty_list_is_nobody() {
        let here = local("/code/shop");
        let shop = [resolved("/code/shop", &[])];
        assert_eq!(belongs(None, Some(&here)), Belongs::Shared);
        assert_eq!(belongs(None, None), Belongs::Shared);
        assert_eq!(belongs(Some(&[]), Some(&here)), Belongs::Other);
        assert_eq!(belongs(Some(&shop), Some(&here)), Belongs::Project);
        assert_eq!(
            belongs(Some(&shop), Some(&local("/code/blog"))),
            Belongs::Other
        );
        assert_eq!(belongs(Some(&shop), None), Belongs::Other);
    }
}
