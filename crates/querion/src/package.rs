//! The versions of the packages a project installed, for the package
//! conditions of language server entries.

use std::fs;
use std::path::Path;

use semver::{Comparator, Op, Version, VersionReq};
use serde_json::Value;

/// The version of package `name` for the file at `path`, looked up as
/// Node resolves it from the file's directory up to `root`: the first
/// `node_modules/<name>/package.json`, else the lowest version the first
/// `package.json` naming it as a dependency allows. `None` when neither
/// is found.
pub(crate) fn installed_version(path: &Path, root: &Path, name: &str) -> Option<Version> {
    let dirs = || {
        path.parent()
            .into_iter()
            .flat_map(Path::ancestors)
            .take_while(|dir| dir.starts_with(root))
    };
    dirs()
        .find_map(|dir| installed(&dir.join("node_modules").join(name).join("package.json")))
        .or_else(|| dirs().find_map(|dir| declared(&dir.join("package.json"), name)))
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn installed(manifest: &Path) -> Option<Version> {
    Version::parse(read(manifest)?.get("version")?.as_str()?.trim()).ok()
}

fn declared(manifest: &Path, name: &str) -> Option<Version> {
    let manifest = read(manifest)?;
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .find_map(|table| manifest.get(table)?.get(name)?.as_str())
        .and_then(lowest)
}

/// The lowest version a range such as `^2.6.12` or `~3.4` allows; `None`
/// for one without a lower bound, such as `<3` or `*`.
fn lowest(range: &str) -> Option<Version> {
    let first = range.split("||").next()?;
    let first = first.split(" - ").next()?;
    let mut comparators: Vec<String> = Vec::new();
    let mut pending = String::new();
    for token in first.split_whitespace() {
        let version = token.trim_start_matches(['<', '>', '=', '~', '^']);
        let operator = &token[..token.len() - version.len()];
        pending.push_str(operator);
        if !version.is_empty() {
            comparators.push(format!("{pending}{}", version.trim_start_matches('v')));
            pending.clear();
        }
    }
    let requirement = VersionReq::parse(&comparators.join(", ")).ok()?;
    requirement
        .comparators
        .iter()
        .find(|comparator| {
            matches!(
                comparator.op,
                Op::Exact | Op::GreaterEq | Op::Tilde | Op::Caret | Op::Wildcard
            )
        })
        .map(
            |&Comparator {
                 major,
                 minor,
                 patch,
                 ref pre,
                 ..
             }| Version {
                pre: pre.clone(),
                ..Version::new(major, minor.unwrap_or(0), patch.unwrap_or(0))
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn write(dir: &Path, relative: &str, text: &str) {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{err}"));
    }

    #[test]
    fn installed_packages_win_over_declared_ranges_nearest_first() {
        let dir = TestDir::new("package-versions");
        let root = dir.path();
        write(
            root,
            "package.json",
            r#"{"dependencies": {"vue": "^2.6.12"}}"#,
        );
        write(
            root,
            "node_modules/vue/package.json",
            r#"{"version": "2.6.14"}"#,
        );
        write(
            root,
            "app/package.json",
            r#"{"devDependencies": {"vue": "~3.4"}}"#,
        );
        write(
            root,
            "app/node_modules/vue/package.json",
            r#"{"version": "3.5.0-beta.2"}"#,
        );
        write(
            root,
            "lib/package.json",
            r#"{"peerDependencies": {"vue": "^2.7.0 || ^3.0.0"}}"#,
        );
        let version = |file: &str| installed_version(&root.join(file), root, "vue");
        assert_eq!(version("src/App.vue"), Version::parse("2.6.14").ok());
        assert_eq!(
            version("app/src/App.vue"),
            Version::parse("3.5.0-beta.2").ok()
        );
        assert_eq!(version("lib/a.vue"), Version::parse("2.6.14").ok());
        assert_eq!(
            installed_version(&root.join("app/a.vue"), &root.join("app"), "react"),
            None
        );
        fs::remove_dir_all(root.join("node_modules")).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(version("src/App.vue"), Version::parse("2.6.12").ok());
        assert_eq!(version("lib/a.vue"), Version::parse("2.7.0").ok());
    }

    #[test]
    fn ranges_give_their_lowest_version() {
        let cases = [
            ("^2.6.12", Some("2.6.12")),
            ("~3.4", Some("3.4.0")),
            (">=2.7.0 <3", Some("2.7.0")),
            ("3", Some("3.0.0")),
            ("v2.6.0", Some("2.6.0")),
            ("<3", None),
            ("*", None),
            ("latest", None),
            ("github:vuejs/vue", None),
        ];
        for (range, expected) in cases {
            assert_eq!(
                lowest(range),
                expected.and_then(|text| Version::parse(text).ok()),
                "{range}"
            );
        }
    }
}
