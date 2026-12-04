//! The file operations a server registered for: which created, renamed
//! and deleted paths it hears about.

use globset::GlobBuilder;

use crate::protocol::{
    FileOperationFilter, FileOperationRegistrationOptions, FileOperationsOptions,
};

/// Whether a filter is for files, folders or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Folder,
}

/// One registered filter: a glob over the absolute path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilter {
    pub scheme: Option<String>,
    pub glob: String,
    pub kind: Option<FileKind>,
    pub ignore_case: bool,
}

impl FileFilter {
    fn of(filter: &FileOperationFilter) -> Self {
        Self {
            scheme: filter.scheme.clone(),
            glob: filter.pattern.glob.clone(),
            kind: match filter.pattern.matches.as_deref() {
                Some("file") => Some(FileKind::File),
                Some("folder") => Some(FileKind::Folder),
                _ => None,
            },
            ignore_case: filter
                .pattern
                .options
                .as_ref()
                .and_then(|options| options.ignore_case)
                .unwrap_or(false),
        }
    }

    /// Whether the file at the absolute `path`, a directory when `dir`,
    /// is one the filter takes. A glob that does not parse takes none.
    #[must_use]
    pub fn matches(&self, path: &str, dir: bool) -> bool {
        if self
            .scheme
            .as_deref()
            .is_some_and(|scheme| scheme != "file")
        {
            return false;
        }
        match self.kind {
            Some(FileKind::File) if dir => return false,
            Some(FileKind::Folder) if !dir => return false,
            _ => {}
        }
        GlobBuilder::new(&self.glob)
            .literal_separator(true)
            .case_insensitive(self.ignore_case)
            .backslash_escape(true)
            .build()
            .is_ok_and(|glob| glob.compile_matcher().is_match(path))
    }
}

/// The filters of each file operation message; empty for one the server
/// did not register.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileOperations {
    pub did_create: Vec<FileFilter>,
    pub will_rename: Vec<FileFilter>,
    pub did_rename: Vec<FileFilter>,
    pub did_delete: Vec<FileFilter>,
}

impl FileOperations {
    pub(crate) fn of(options: Option<&FileOperationsOptions>) -> Self {
        let filters = |options: Option<&FileOperationRegistrationOptions>| {
            options.map_or_default(|options| options.filters.iter().map(FileFilter::of).collect())
        };
        let Some(options) = options else {
            return Self::default();
        };
        Self {
            did_create: filters(options.did_create.as_ref()),
            will_rename: filters(options.will_rename.as_ref()),
            did_rename: filters(options.did_rename.as_ref()),
            did_delete: filters(options.did_delete.as_ref()),
        }
    }
}

/// Whether any of `filters` takes the path.
#[must_use]
pub fn any_matches(filters: &[FileFilter], path: &str, dir: bool) -> bool {
    filters.iter().any(|filter| filter.matches(path, dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(glob: &str, kind: Option<FileKind>, ignore_case: bool) -> FileFilter {
        FileFilter {
            scheme: Some("file".to_owned()),
            glob: glob.to_owned(),
            kind,
            ignore_case,
        }
    }

    #[test]
    fn globs_take_any_depth_alternatives_and_classes() {
        let rust = filter("**/*.rs", Some(FileKind::File), false);
        assert!(rust.matches("/w/src/a.rs", false));
        assert!(!rust.matches("/w/src/a.rs", true));
        assert!(!rust.matches("/w/src/a.rsx", false));
        let either = filter("**/*.{ts,tsx}", None, false);
        assert!(either.matches("/w/a.tsx", false));
        assert!(either.matches("/w/a.ts", true));
        assert!(!either.matches("/w/a.js", false));
        let class = filter("**/[!_]*.py", None, false);
        assert!(class.matches("/w/a.py", false));
        assert!(!class.matches("/w/_a.py", false));
        let star = filter("/w/*.rs", None, false);
        assert!(!star.matches("/w/src/a.rs", false));
    }

    #[test]
    fn a_registered_filter_keeps_its_kind() {
        let kind = |matches: Option<&str>| {
            let filter: FileOperationFilter = serde_json::from_value(serde_json::json!({
                "pattern": {"glob": "**", "matches": matches}
            }))
            .unwrap_or_else(|err| panic!("{err}"));
            FileFilter::of(&filter).kind
        };
        assert_eq!(kind(Some("file")), Some(FileKind::File));
        assert_eq!(kind(Some("folder")), Some(FileKind::Folder));
        assert_eq!(kind(None), None);
    }

    #[test]
    fn folders_case_and_scheme_are_kept_to() {
        let folders = filter("**", Some(FileKind::Folder), false);
        assert!(folders.matches("/w/src", true));
        assert!(!folders.matches("/w/a.rs", false));
        let upper = filter("**/*.RS", None, true);
        assert!(upper.matches("/w/a.rs", false));
        assert!(!filter("**/*.RS", None, false).matches("/w/a.rs", false));
        let untitled = FileFilter {
            scheme: Some("untitled".to_owned()),
            ..filter("**", None, false)
        };
        assert!(!untitled.matches("/w/a.rs", false));
        assert!(!filter("[", None, false).matches("/w/[", false));
    }
}
