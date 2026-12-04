use std::path::{Path, PathBuf};

use querion_remote::{Target, TargetPath};

/// Entries a connection's `projects` has at most.
pub const PROJECTS_MAX: usize = 64;

/// One entry of a connection's `projects`: it covers the projects at or
/// below its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    /// As written in the file.
    pub written: String,
    pub place: EntryPlace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryPlace {
    Local {
        /// The path with `~` expanded, once the home is known.
        path: Option<PathBuf>,
        /// The directory's real path, while it exists.
        canonical: Option<PathBuf>,
    },
    Remote {
        /// `ssh://[user@]host[:port]`, as a remote Querion's projects are
        /// keyed by.
        authority: String,
        path: TargetPath,
    },
}

/// The project a Querion works in.
#[derive(Debug, Clone, Copy)]
pub struct Here<'a> {
    /// The authority of a remote Querion's target.
    pub authority: Option<&'a str>,
    pub root: &'a Path,
    /// The home directory of the machine the project is on, once known.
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
        let place = if querion_remote::is_target(written.as_bytes()) {
            let rest = &written["ssh://".len()..];
            if !rest.contains('/') {
                return Err("is a target without a path".to_owned());
            }
            let target = Target::parse(written.as_bytes()).map_err(|err| err.to_string())?;
            EntryPlace::Remote {
                authority: target.authority(),
                path: target.path,
            }
        } else if written.starts_with('/') {
            EntryPlace::Local {
                path: Some(PathBuf::from(written)),
                canonical: None,
            }
        } else if written == "~" || written.starts_with("~/") {
            EntryPlace::Local {
                path: None,
                canonical: None,
            }
        } else {
            return Err("is not a directory from / or ~/, or an ssh:// target".to_owned());
        };
        Ok(Self {
            written: written.to_owned(),
            place,
        })
    }

    /// Expands `~` with `home` and takes the real path `canonical` gives.
    pub(super) fn resolve(
        &mut self,
        home: Option<&Path>,
        canonical: &dyn Fn(&Path) -> Option<PathBuf>,
    ) {
        let EntryPlace::Local {
            path,
            canonical: real,
        } = &mut self.place
        else {
            return;
        };
        if let Some(rest) = self.written.strip_prefix('~') {
            *path = home.map(|home| home.join(rest.trim_start_matches('/')));
        }
        *real = path.as_deref().and_then(canonical);
    }

    /// Whether it covers the project `here`: the root at or below its
    /// directory, whole components compared.
    #[must_use]
    pub fn covers(&self, here: &Here<'_>) -> bool {
        match (&self.place, here.authority) {
            (EntryPlace::Local { path, canonical }, None) => [path, canonical]
                .into_iter()
                .flatten()
                .any(|dir| here.root.starts_with(dir)),
            (EntryPlace::Remote { authority, path }, Some(at)) if authority == at => match path {
                TargetPath::Absolute(dir) => here.root.starts_with(dir),
                TargetPath::Home(_) => here
                    .home
                    .is_some_and(|home| here.root.starts_with(path.resolve(home))),
            },
            _ => false,
        }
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
            authority: None,
            root: Path::new(root),
            home: Some(Path::new("/home/me")),
        }
    }

    fn remote<'a>(authority: &'a str, root: &'a str) -> Here<'a> {
        Here {
            authority: Some(authority),
            root: Path::new(root),
            home: Some(Path::new("/home/deploy")),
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
    fn remote_entries_need_the_same_authority() {
        let shop = entry("ssh://deploy@example.com/srv/shop");
        assert!(shop.covers(&remote("ssh://deploy@example.com", "/srv/shop")));
        assert!(shop.covers(&remote("ssh://deploy@example.com", "/srv/shop/a")));
        assert!(!shop.covers(&remote("ssh://example.com", "/srv/shop")));
        assert!(!shop.covers(&remote("ssh://deploy@example.com:2222", "/srv/shop")));
        assert!(!shop.covers(&local("/srv/shop")));
        let port = entry("ssh://deploy@example.com:2222/srv/shop");
        assert!(port.covers(&remote("ssh://deploy@example.com:2222", "/srv/shop")));
        assert!(!port.covers(&remote("ssh://deploy@example.com", "/srv/shop")));
        let home = entry("ssh://deploy@example.com/~/shop");
        assert!(home.covers(&remote("ssh://deploy@example.com", "/home/deploy/shop")));
        let no_home = Here {
            home: None,
            ..remote("ssh://deploy@example.com", "/home/deploy/shop")
        };
        assert!(!home.covers(&no_home));
        let local_entry = resolved("/srv/shop", &[]);
        assert!(!local_entry.covers(&remote("ssh://deploy@example.com", "/srv/shop")));
    }

    #[test]
    fn bad_entries_say_why() {
        for (written, why) in [
            (
                "code/shop",
                "is not a directory from / or ~/, or an ssh:// target",
            ),
            (
                "~me/shop",
                "is not a directory from / or ~/, or an ssh:// target",
            ),
            ("", "is not a directory from / or ~/, or an ssh:// target"),
            ("/a\nb", "has a control character"),
            ("ssh://example.com", "is a target without a path"),
            ("ssh:///srv", "the target names no host"),
            ("ssh://h:x/srv", "\"x\" is not a port"),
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
