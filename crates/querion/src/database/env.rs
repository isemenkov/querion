//! A project's `.env`, read for the connection form: a regular file of
//! at most 256 KiB, through the project's backend.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use querion_editor::Answer;
use zeroize::Zeroizing;

use crate::file::ReadAs;
use crate::remote::Backend;

/// Bytes a `.env` has at most.
const LIMIT: u64 = 256 * 1024;
const TOO_LARGE: &str = ".env is over 256 KiB";

/// The text of the `.env` at `path`, or why it is not read.
pub(crate) fn read(backend: &Backend, path: &Path) -> Result<Answer, String> {
    let text = match backend {
        Backend::Local => read_local(path),
        Backend::Remote(_) => read_remote(backend, path),
    };
    text.map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => "the project has no .env".to_owned(),
        io::ErrorKind::FileTooLarge => TOO_LARGE.to_owned(),
        io::ErrorKind::InvalidInput => ".env is not a file".to_owned(),
        io::ErrorKind::InvalidData => ".env is not UTF-8".to_owned(),
        _ => format!(".env: {err}"),
    })
}

fn read_local(path: &Path) -> io::Result<Answer> {
    // Opening a pipe would wait for its writer.
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Zeroizing::new(vec![0; usize::try_from(len).unwrap_or(0)]);
    let mut filled = 0;
    while filled < bytes.len() {
        match file.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    bytes.truncate(filled);
    if std::str::from_utf8(&bytes).is_err() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = String::from_utf8(std::mem::take(&mut *bytes)).unwrap_or_default();
    Ok(Answer::new(text))
}

fn read_remote(backend: &Backend, path: &Path) -> io::Result<Answer> {
    let stamp = backend
        .stamps(&[path.to_path_buf()])
        .pop()
        .unwrap_or_else(|| Err(io::ErrorKind::NotFound.into()))?
        .ok_or(io::ErrorKind::NotFound)?;
    if stamp.len() > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let loaded = backend.read(path, ReadAs::Text)?;
    if loaded.file.read_only.is_some() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let text = loaded.file.text.to_string();
    if text.len() as u64 > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(Answer::new(text))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::test_dir::TestDir;

    fn dir() -> TestDir {
        TestDir::new("db-env")
    }

    #[test]
    fn a_env_is_read_whole() {
        let dir = dir();
        let path = dir.path().join(".env");
        std::fs::write(&path, "DB_CONNECTION=pgsql\n").unwrap_or_else(|err| panic!("{err}"));
        let text = read(&Backend::Local, &path).map(|text| text.as_str().to_owned());
        assert_eq!(text.as_deref(), Ok("DB_CONNECTION=pgsql\n"));
    }

    #[test]
    fn a_link_to_a_env_is_followed() {
        let dir = dir();
        let path = dir.path().join("real.env");
        std::fs::write(&path, "A=1\n").unwrap_or_else(|err| panic!("{err}"));
        let link = dir.path().join(".env");
        symlink(&path, &link).unwrap_or_else(|err| panic!("{err}"));
        assert!(read(&Backend::Local, &link).is_ok());
    }

    #[test]
    fn what_is_not_read_says_why() {
        let dir = dir();
        let path = dir.path().join(".env");
        assert_eq!(
            read(&Backend::Local, &path).err().as_deref(),
            Some("the project has no .env")
        );
        std::fs::create_dir(&path).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            read(&Backend::Local, &path).err().as_deref(),
            Some(".env is not a file")
        );
        let large = dir.path().join("large.env");
        std::fs::write(&large, vec![b'a'; 256 * 1024 + 1]).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            read(&Backend::Local, &large).err().as_deref(),
            Some(TOO_LARGE)
        );
        let binary = dir.path().join("binary.env");
        std::fs::write(&binary, b"A=\xff\n").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            read(&Backend::Local, &binary).err().as_deref(),
            Some(".env is not UTF-8")
        );
    }
}
