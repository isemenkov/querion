//! The preview of a closed file for the picker, read and parsed on a
//! worker.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use glyph_core::Rope;
use glyph_editor::{Grammar, PREVIEW_BYTES, PREVIEW_PARSE_BYTES, PickerId, PreviewFile, Syntax};

use crate::file::{BOM, HEAD};

/// One preview the editor asked for.
#[derive(Debug, Clone)]
pub(crate) struct PreviewJob {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
    pub(crate) grammar: Option<Grammar>,
}

#[derive(Debug)]
pub(crate) struct PreviewDone {
    pub(crate) picker: PickerId,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
    pub(crate) file: PreviewFile,
}

impl PreviewJob {
    pub(crate) fn run(self) -> PreviewDone {
        let file = read(&self.path, self.grammar);
        self.done(file)
    }

    pub(crate) fn done(self, file: PreviewFile) -> PreviewDone {
        PreviewDone {
            picker: self.picker,
            generation: self.generation,
            path: self.path,
            file,
        }
    }
}

/// The file's text as `open` reads it (without its byte order mark,
/// invalid UTF-8 decoded lossily), parsed with `grammar` when at most
/// `PREVIEW_PARSE_BYTES`; a message for a binary file (a NUL in its
/// head), one over `PREVIEW_BYTES` or one that cannot be read.
pub(crate) fn read(path: &Path, grammar: Option<Grammar>) -> PreviewFile {
    match bytes(path) {
        Ok(Some(bytes)) => decode(&bytes, grammar),
        Ok(None) => PreviewFile::Message("file too large to preview".to_owned()),
        Err(err) => PreviewFile::Message(format!("cannot read the file: {err}")),
    }
}

/// At most `PREVIEW_BYTES` of a regular file; `None` past them.
fn bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > PREVIEW_BYTES as u64 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= PREVIEW_BYTES).then_some(bytes))
}

fn decode(bytes: &[u8], grammar: Option<Grammar>) -> PreviewFile {
    if bytes[..bytes.len().min(HEAD)].contains(&0) {
        return PreviewFile::Message("binary file".to_owned());
    }
    let body = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let text = match std::str::from_utf8(body) {
        Ok(text) => Rope::from_str(text),
        Err(_) => Rope::from_str(&String::from_utf8_lossy(body)),
    };
    let syntax = grammar
        .filter(|_| text.len_bytes() <= PREVIEW_PARSE_BYTES)
        .and_then(|grammar| {
            let tree = glyph_syntax::parse(grammar, &text, None)?;
            let mut syntax = Syntax::new(grammar);
            syntax.set_tree(tree);
            Some(syntax)
        });
    PreviewFile::Text { text, syntax }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    fn preview(dir: &TestDir, name: &str, bytes: &[u8], grammar: Option<Grammar>) -> PreviewFile {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap_or_else(|err| panic!("{err}"));
        read(&path, grammar)
    }

    fn text(file: &PreviewFile) -> Option<(String, bool)> {
        match file {
            PreviewFile::Text { text, syntax } => Some((text.to_string(), syntax.is_some())),
            PreviewFile::Message(_) => None,
        }
    }

    fn message(file: &PreviewFile) -> Option<&str> {
        match file {
            PreviewFile::Message(message) => Some(message),
            PreviewFile::Text { .. } => None,
        }
    }

    #[test]
    fn text_loses_its_bom_and_gets_its_grammar() {
        let dir = TestDir::new("preview");
        let rust = preview(
            &dir,
            "a.rs",
            b"\xEF\xBB\xBFfn main() {}\n",
            Some(Grammar::Rust),
        );
        assert_eq!(text(&rust), Some(("fn main() {}\n".to_owned(), true)));
        let plain = preview(&dir, "a.unknown", b"x\n", None);
        assert_eq!(text(&plain), Some(("x\n".to_owned(), false)));
    }

    #[test]
    fn invalid_utf8_is_lossy() {
        let dir = TestDir::new("preview");
        let file = preview(&dir, "bad.txt", b"a\xFFb", None);
        assert_eq!(text(&file), Some(("a\u{fffd}b".to_owned(), false)));
    }

    #[test]
    fn a_nul_in_the_head_is_binary_and_past_it_text() {
        let dir = TestDir::new("preview");
        let file = preview(&dir, "bin", b"ab\0cd", None);
        assert_eq!(message(&file), Some("binary file"));
        let mut late = vec![b'a'; HEAD];
        late.push(0);
        let file = preview(&dir, "late", &late, None);
        assert!(text(&file).is_some());
    }

    #[test]
    fn over_the_caps() {
        let dir = TestDir::new("preview");
        let big = vec![b'a'; PREVIEW_BYTES + 1];
        let file = preview(&dir, "big.txt", &big, None);
        assert_eq!(message(&file), Some("file too large to preview"));
        let mut parse = b"fn a() {}\n".repeat(PREVIEW_PARSE_BYTES / 10 + 1);
        parse.truncate(PREVIEW_PARSE_BYTES + 1);
        let file = preview(&dir, "big.rs", &parse, Some(Grammar::Rust));
        assert_eq!(text(&file).map(|(_, parsed)| parsed), Some(false));
    }

    #[test]
    fn a_missing_file_or_directory_says_why() {
        let dir = TestDir::new("preview");
        let gone = read(&dir.path().join("gone"), None);
        assert!(message(&gone).is_some_and(|m| m.starts_with("cannot read the file: ")));
        let not_file = read(dir.path(), None);
        assert_eq!(
            message(&not_file),
            Some("cannot read the file: not a regular file")
        );
    }
}
