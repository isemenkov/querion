//! JavaScript and TypeScript module specifiers turned into files: a
//! relative path from the importing file's folder, or one of the
//! `compilerOptions.paths` of the nearest `tsconfig.json` or
//! `jsconfig.json`; then an imported name followed through the
//! re-exports of barrel files to the file and byte that declare it.
//! Package specifiers are not resolved.

use std::path::{Component, Path, PathBuf};

use querion_core::Rope;
use querion_syntax::{Grammar, Imported, ReExport};
use serde_json::Value;

/// The extensions tried after a specifier, in order.
const EXTENSIONS: [&str; 6] = ["vue", "js", "ts", "jsx", "tsx", "mjs"];
/// The files a name is followed through at most.
const MAX_FILES: usize = 8;
const CONFIGS: [&str; 2] = ["tsconfig.json", "jsconfig.json"];

/// A place a name was followed to, with the text of its file.
#[derive(Debug)]
pub(crate) struct Landing {
    pub(crate) path: PathBuf,
    pub(crate) text: Rope,
    pub(crate) byte: usize,
}

/// The file `specifier` names when imported from the file `from`, its
/// config looked for from `from`'s folder up to `root`.
pub(crate) fn resolve(specifier: &str, from: &Path, root: &Path) -> Option<PathBuf> {
    let folder = from.parent()?;
    if specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier == "."
        || specifier == ".."
    {
        return file_of(&folder.join(specifier));
    }
    if specifier.starts_with('/') {
        return file_of(Path::new(specifier));
    }
    let (config, options) = config(folder, root)?;
    let base = config.parent()?;
    let base = options
        .get("baseUrl")
        .and_then(Value::as_str)
        .map_or_else(|| base.to_path_buf(), |url| base.join(url));
    let paths = options.get("paths")?.as_object()?;
    let mut matched: Vec<(usize, String, &Vec<Value>)> = paths
        .iter()
        .filter_map(|(pattern, targets)| {
            let targets = targets.as_array()?;
            let rank_and_rest = match pattern.split_once('*') {
                None => (pattern == specifier).then(|| (usize::MAX, String::new())),
                Some((prefix, suffix)) => specifier
                    .strip_prefix(prefix)
                    .and_then(|rest| rest.strip_suffix(suffix))
                    .map(|rest| (prefix.len(), rest.to_owned())),
            }?;
            Some((rank_and_rest.0, rank_and_rest.1, targets))
        })
        .collect();
    matched.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    matched.into_iter().find_map(|(_, rest, targets)| {
        targets
            .iter()
            .filter_map(Value::as_str)
            .find_map(|target| file_of(&base.join(target.replacen('*', &rest, 1))))
    })
}

/// Where `name` exported by `file` is declared: followed through
/// re-exports, at most `MAX_FILES` files each once; the top of the last
/// file reached when its declaration is not found, the top of a `.vue`
/// file for its default export.
pub(crate) fn follow(file: &Path, name: &Imported, root: &Path) -> Option<Landing> {
    let mut visited = Vec::new();
    find(file, name, root, &mut visited).or_else(|| top(file))
}

fn find(file: &Path, name: &Imported, root: &Path, visited: &mut Vec<PathBuf>) -> Option<Landing> {
    if visited.len() >= MAX_FILES || visited.iter().any(|seen| seen == file) {
        return None;
    }
    visited.push(file.to_path_buf());
    let grammar = grammar_of(file)?;
    if grammar == Grammar::Vue {
        return (*name == Imported::Default).then(|| top(file)).flatten();
    }
    let key = match name {
        Imported::Default => "default",
        Imported::Named(key) => key.as_str(),
        Imported::Namespace => return top(file),
    };
    let text = read(file)?;
    let tree = querion_syntax::parse(grammar, &text, None)?;
    let exports = querion_syntax::exports(&tree, &text);
    if let Some(byte) = exports.declared(key) {
        return Some(Landing {
            path: file.to_path_buf(),
            text,
            byte,
        });
    }
    for reexport in &exports.reexports {
        if let ReExport::Named {
            exported,
            imported,
            path,
        } = reexport
            && exported == key
        {
            let target = resolve(path, file, root)?;
            return find(&target, imported, root, visited).or_else(|| top(&target));
        }
    }
    if key == "default" {
        return None;
    }
    exports
        .reexports
        .iter()
        .find_map(|reexport| match reexport {
            ReExport::All { path } => {
                let target = resolve(path, file, root)?;
                find(&target, name, root, visited)
            }
            ReExport::Named { .. } => None,
        })
}

fn top(file: &Path) -> Option<Landing> {
    Some(Landing {
        path: file.to_path_buf(),
        text: read(file)?,
        byte: 0,
    })
}

fn read(file: &Path) -> Option<Rope> {
    crate::file::read(file, crate::file::ReadAs::Text)
        .ok()
        .map(|loaded| loaded.file.text)
}

fn grammar_of(file: &Path) -> Option<Grammar> {
    match file.extension()?.to_str()? {
        "js" | "mjs" | "cjs" | "jsx" => Some(Grammar::Javascript),
        "ts" | "mts" | "cts" => Some(Grammar::Typescript),
        "tsx" => Some(Grammar::Tsx),
        "vue" => Some(Grammar::Vue),
        _ => None,
    }
}

/// The first existing file of `path` as written, with each extension,
/// then its `index` with each.
fn file_of(path: &Path) -> Option<PathBuf> {
    let path = lexical(path);
    if path.is_file() {
        return Some(path);
    }
    let path = path.as_path();
    let with = |base: &Path| {
        EXTENSIONS.iter().find_map(|extension| {
            let mut name = base.as_os_str().to_owned();
            name.push(".");
            name.push(extension);
            let candidate = PathBuf::from(name);
            candidate.is_file().then_some(candidate)
        })
    };
    with(path).or_else(|| with(&path.join("index")))
}

/// `path` with its `.` and `..` parts resolved without the file
/// system, so a place shows as the editor names the file.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(part);
                }
            }
            _ => out.push(part),
        }
    }
    out
}

/// The nearest config from `folder` up to `root` and its
/// `compilerOptions`; one that does not parse is passed over.
fn config(folder: &Path, root: &Path) -> Option<(PathBuf, serde_json::Map<String, Value>)> {
    for dir in folder.ancestors() {
        for name in CONFIGS {
            let path = dir.join(name);
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let options = serde_json::from_str::<Value>(&plain_json(&source))
                .ok()
                .and_then(|value| value.get("compilerOptions")?.as_object().cloned());
            if let Some(options) = options {
                return Some((path, options));
            }
        }
        if dir == root || !dir.starts_with(root) {
            break;
        }
    }
    None
}

/// `source` without comments and trailing commas, which `tsconfig.json`
/// and `jsconfig.json` allow and JSON does not.
fn plain_json(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for skipped in chars.by_ref() {
                    if last == '*' && skipped == '/' {
                        break;
                    }
                    last = skipped;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    let mut cleaned = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(at) = rest.find(',') {
        cleaned.push_str(&rest[..at]);
        let after = rest[at + 1..].trim_start();
        if !(after.starts_with('}') || after.starts_with(']')) || in_quotes(&cleaned) {
            cleaned.push(',');
        }
        rest = &rest[at + 1..];
    }
    cleaned.push_str(rest);
    cleaned
}

/// Whether the end of `text` lies inside a JSON string.
fn in_quotes(text: &str) -> bool {
    let mut inside = false;
    let mut escaped = false;
    for c in text.chars() {
        match (escaped, c) {
            (true, _) => escaped = false,
            (false, '\\') if inside => escaped = true,
            (false, '"') => inside = !inside,
            _ => {}
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_dir::TestDir;

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
        }
        fs::write(&path, text).unwrap_or_else(|e| panic!("{e}"));
        path
    }

    /// A Vue 2 app laid out like the probed one: `@/` through a
    /// `jsconfig.json` with comments, a feature importing a sibling's
    /// folder and a barrel that re-exports a component folder.
    fn project() -> TestDir {
        let dir = TestDir::new("module-path");
        let root = dir.path();
        write(
            root,
            "jsconfig.json",
            "{\n  // aliases\n  \"compilerOptions\": {\n    /* src */\n    \"paths\": { \"@/*\": [\"src/*\"], },\n  },\n}\n",
        );
        write(
            root,
            "src/features/balance/ui/balance/index.vue",
            "<template />\n",
        );
        write(
            root,
            "src/features/balance/ui/user-balance/index.vue",
            "<template />\n",
        );
        write(
            root,
            "src/shared/ui/divider/index.js",
            "export { default as Divider } from './divider';\n",
        );
        write(
            root,
            "src/shared/ui/divider/divider/index.vue",
            "<template />\n",
        );
        dir
    }

    fn from(dir: &TestDir) -> PathBuf {
        dir.path().join("src/features/balance/ui/balance/index.vue")
    }

    #[test]
    fn a_relative_folder_resolves_to_its_index_vue() {
        let dir = project();
        assert_eq!(
            resolve("../user-balance", &from(&dir), dir.path()),
            Some(
                dir.path()
                    .join("src/features/balance/ui/user-balance/index.vue")
            )
        );
        assert_eq!(resolve("../missing", &from(&dir), dir.path()), None);
    }

    #[test]
    fn an_alias_resolves_through_a_jsconfig_with_comments_and_trailing_commas() {
        let dir = project();
        assert_eq!(
            resolve("@/shared/ui/divider", &from(&dir), dir.path()),
            Some(dir.path().join("src/shared/ui/divider/index.js"))
        );
        assert_eq!(resolve("vue", &from(&dir), dir.path()), None);
    }

    #[test]
    fn candidates_are_tried_in_order() {
        let dir = TestDir::new("module-path-order");
        let root = dir.path();
        let from = write(root, "a.vue", "");
        write(root, "b.js", "");
        write(root, "b.ts", "");
        write(root, "b/index.vue", "");
        write(root, "c/index.ts", "");
        write(root, "d.vue", "");
        assert_eq!(resolve("./b", &from, root), Some(root.join("b.js")));
        assert_eq!(resolve("./c", &from, root), Some(root.join("c/index.ts")));
        assert_eq!(resolve("./d.vue", &from, root), Some(root.join("d.vue")));
    }

    #[test]
    fn base_url_and_the_longest_pattern_win() {
        let dir = TestDir::new("module-path-base");
        let root = dir.path();
        write(
            root,
            "app/tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":"./src","paths":{"~/*":["missing/*","lib/*"],"~/ui/*":["ui/*"],"exact":["lib/x"]}}}"#,
        );
        let from = write(root, "app/src/a.ts", "");
        write(root, "app/src/lib/x.ts", "");
        write(root, "app/src/lib/ui/b.ts", "");
        write(root, "app/src/ui/b.ts", "");
        assert_eq!(
            resolve("~/x", &from, root),
            Some(root.join("app/src/lib/x.ts"))
        );
        assert_eq!(
            resolve("~/ui/b", &from, root),
            Some(root.join("app/src/ui/b.ts"))
        );
        assert_eq!(
            resolve("exact", &from, root),
            Some(root.join("app/src/lib/x.ts"))
        );
    }

    #[test]
    fn a_barrel_leads_to_the_component_folder() {
        let dir = project();
        let barrel = dir.path().join("src/shared/ui/divider/index.js");
        let landing = follow(&barrel, &Imported::Named("Divider".to_owned()), dir.path());
        let landing = landing.unwrap_or_else(|| panic!("no landing"));
        assert_eq!(
            landing.path,
            dir.path().join("src/shared/ui/divider/divider/index.vue")
        );
        assert_eq!(landing.byte, 0);
    }

    #[test]
    fn a_name_is_found_through_export_star_and_lands_on_its_declaration() {
        let dir = TestDir::new("module-path-star");
        let root = dir.path();
        let index = write(
            root,
            "index.ts",
            "export * from './a';\nexport * from './b';\n",
        );
        write(root, "a.ts", "export const other = 1;\n");
        let b = write(root, "b.ts", "// b\nexport function wanted() {}\n");
        let landing = follow(&index, &Imported::Named("wanted".to_owned()), root)
            .unwrap_or_else(|| panic!("no landing"));
        assert_eq!(landing.path, b);
        assert_eq!(landing.byte, "// b\nexport function ".len());
        let default = follow(&index, &Imported::Default, root).unwrap_or_else(|| panic!("none"));
        assert_eq!((default.path, default.byte), (index, 0));
    }

    #[test]
    fn a_cycle_and_a_missing_target_stop_at_the_top_of_a_file() {
        let dir = TestDir::new("module-path-cycle");
        let root = dir.path();
        let a = write(root, "a.js", "export { x } from './b';\n");
        write(root, "b.js", "export { x } from './a';\n");
        let landing = follow(&a, &Imported::Named("x".to_owned()), root)
            .unwrap_or_else(|| panic!("no landing"));
        assert_eq!((landing.path, landing.byte), (a, 0));
        let c = write(root, "c.js", "export { y } from './gone';\n");
        let landing = follow(&c, &Imported::Named("y".to_owned()), root)
            .unwrap_or_else(|| panic!("no landing"));
        assert_eq!((landing.path, landing.byte), (c, 0));
    }

    #[test]
    fn following_stops_after_the_file_limit() {
        let dir = TestDir::new("module-path-cap");
        let root = dir.path();
        for n in 0..MAX_FILES + 2 {
            write(
                root,
                &format!("f{n}.js"),
                &format!("export {{ x }} from './f{}';\n", n + 1),
            );
        }
        write(
            root,
            &format!("f{}.js", MAX_FILES + 2),
            "export const x = 1;\n",
        );
        let landing = follow(&root.join("f0.js"), &Imported::Named("x".to_owned()), root)
            .unwrap_or_else(|| panic!("no landing"));
        assert_eq!(landing.path, root.join(format!("f{MAX_FILES}.js")));
        assert_eq!(landing.byte, 0);
    }

    #[test]
    fn comments_and_trailing_commas_leave_strings_alone() {
        assert_eq!(
            plain_json("{\"a\": \"x // y, }\", /* c */ \"b\": [1,],}"),
            "{\"a\": \"x // y, }\",   \"b\": [1]}"
        );
    }
}
