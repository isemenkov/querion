use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Barrier};

use super::*;
use crate::test_dir::TestDir;

const ROOT: &str = "/p";

fn socket(dir: &TestDir) -> PathBuf {
    dir.path()
        .join("querion")
        .join(format!("{}.sock", session::key(Path::new(ROOT))))
}

fn own(dir: &TestDir) -> Listening {
    match claim(Some(dir.path()), Path::new(ROOT), &[], None) {
        Claim::Own(listening) => listening,
        other => panic!("{other:?}"),
    }
}

fn joins(listening: &Listening) -> Receiver<Joined> {
    let (sent, got) = mpsc::channel();
    listening.deliver(move |joined| {
        sent.send(joined).ok();
    });
    got
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path)
        .unwrap_or_else(|err| panic!("{}: {err}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

/// The answer to one raw line written to the socket.
fn exchange(path: &Path, line: &str) -> Reply {
    let mut stream = UnixStream::connect(path).unwrap_or_else(|err| panic!("{err}"));
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap_or_else(|err| panic!("{err}"));
    stream
        .write_all(line.as_bytes())
        .unwrap_or_else(|err| panic!("{err}"));
    let mut answer = String::new();
    BufReader::new(stream)
        .read_line(&mut answer)
        .unwrap_or_else(|err| panic!("{err}"));
    serde_json::from_str(&answer).unwrap_or_else(|err| panic!("{answer:?}: {err}"))
}

#[test]
fn the_first_start_owns_a_private_socket() {
    let dir = TestDir::new("instance-own");
    let _listening = own(&dir);
    let path = socket(&dir);
    assert!(fs::metadata(&path).is_ok_and(|meta| meta.file_type().is_socket()));
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&dir.path().join("querion")), 0o700);
}

#[test]
fn a_remote_root_is_another_project_than_the_same_local_path() {
    let dir = TestDir::new("instance-remote");
    let _local = own(&dir);
    let remote = claim_on(
        Some(dir.path()),
        Some("ssh://box"),
        Path::new(ROOT),
        &[],
        None,
    );
    let Claim::Own(remote) = remote else {
        panic!("{remote:?}");
    };
    let got = joins(&remote);
    let files = [PathBuf::from("/p/a.rs")];
    let joined = claim_on(
        Some(dir.path()),
        Some("ssh://box"),
        Path::new(ROOT),
        &files,
        None,
    );
    assert!(matches!(joined, Claim::Joined), "{joined:?}");
    assert_eq!(
        got.recv_timeout(Duration::from_secs(5))
            .map(|joined| joined.files),
        Ok(files.to_vec())
    );
}

#[test]
fn a_second_start_hands_its_files_and_token_to_the_owner() {
    let dir = TestDir::new("instance-join");
    let listening = own(&dir);
    let got = joins(&listening);
    let files = [PathBuf::from("/p/a.rs")];
    let joined = claim(Some(dir.path()), Path::new(ROOT), &files, Some("token-1"));
    assert!(matches!(joined, Claim::Joined), "{joined:?}");
    assert_eq!(
        got.recv_timeout(Duration::from_secs(5)),
        Ok(Joined {
            files: files.to_vec(),
            token: Some("token-1".to_owned()),
        })
    );
}

#[test]
fn starts_answered_before_the_editor_runs_are_kept_for_it() {
    let dir = TestDir::new("instance-held");
    let listening = own(&dir);
    let joined = claim(Some(dir.path()), Path::new(ROOT), &[], None);
    assert!(matches!(joined, Claim::Joined), "{joined:?}");
    let got = joins(&listening);
    assert_eq!(
        got.recv_timeout(Duration::from_secs(5)),
        Ok(Joined {
            files: Vec::new(),
            token: None,
        })
    );
}

#[test]
fn a_stale_socket_file_is_replaced() {
    let dir = TestDir::new("instance-stale");
    drop(own(&dir));
    let path = socket(&dir);
    let stale = UnixListener::bind(&path).unwrap_or_else(|err| panic!("{err}"));
    drop(stale);
    assert!(path.exists());
    let listening = own(&dir);
    let got = joins(&listening);
    let joined = claim(Some(dir.path()), Path::new(ROOT), &[], None);
    assert!(matches!(joined, Claim::Joined), "{joined:?}");
    assert!(got.recv_timeout(Duration::from_secs(5)).is_ok());
}

#[test]
fn two_starts_at_once_make_one_owner() {
    let dir = TestDir::new("instance-race");
    let runtime = dir.path().to_path_buf();
    let barrier = Arc::new(Barrier::new(2));
    let starts: Vec<_> = (0..2)
        .map(|_| {
            let runtime = runtime.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                claim(Some(&runtime), Path::new(ROOT), &[], None)
            })
        })
        .collect();
    let claims: Vec<Claim> = starts
        .into_iter()
        .map(|start| start.join().unwrap_or_else(|_| panic!("start panicked")))
        .collect();
    let owners = claims
        .iter()
        .filter(|claim| matches!(claim, Claim::Own(_)))
        .count();
    let joined = claims
        .iter()
        .filter(|claim| matches!(claim, Claim::Joined))
        .count();
    assert_eq!((owners, joined), (1, 1), "{claims:?}");
}

#[test]
fn without_a_runtime_dir_a_start_runs_alone() {
    assert!(matches!(
        claim(None, Path::new(ROOT), &[], None),
        Claim::Alone
    ));
    assert!(matches!(
        claim(Some(Path::new("")), Path::new(ROOT), &[], None),
        Claim::Alone
    ));
}

#[test]
fn a_garbage_line_or_another_shape_is_refused() {
    let dir = TestDir::new("instance-garbage");
    let listening = own(&dir);
    let got = joins(&listening);
    let path = socket(&dir);
    let garbage = exchange(&path, "not json\n");
    assert!(!garbage.ok);
    assert!(garbage.error.is_some());
    let newer = exchange(&path, "{\"version\":2,\"files\":[]}\n");
    assert_eq!(
        newer,
        Reply {
            ok: false,
            error: Some("version 2 is not 1".to_owned()),
        }
    );
    let extra = exchange(&path, "{\"version\":1,\"files\":[],\"window\":3}\n");
    assert!(!extra.ok);
    assert!(got.try_recv().is_err());
    let fine = exchange(&path, "{\"version\":1,\"files\":[\"/p/b.rs\"]}\n");
    assert_eq!(
        fine,
        Reply {
            ok: true,
            error: None
        }
    );
    assert!(got.recv_timeout(Duration::from_secs(5)).is_ok());
}

#[test]
fn the_owner_s_exit_removes_its_socket() {
    let dir = TestDir::new("instance-exit");
    let listening = own(&dir);
    let path = socket(&dir);
    assert!(path.exists());
    drop(listening);
    assert!(!path.exists());
    let owner = claim(Some(dir.path()), Path::new(ROOT), &[], None);
    assert!(matches!(owner, Claim::Own(_)), "{owner:?}");
}

#[test]
fn a_switched_querion_answers_for_the_new_root_only() {
    let dir = TestDir::new("instance-switch");
    let old = own(&dir);
    let new = match claim(Some(dir.path()), Path::new("/q"), &[], None) {
        Claim::Own(listening) => listening,
        other => panic!("{other:?}"),
    };
    drop(old);
    let got = joins(&new);
    let joined = claim(Some(dir.path()), Path::new("/q"), &[], Some("token-2"));
    assert!(matches!(joined, Claim::Joined), "{joined:?}");
    assert_eq!(
        got.recv_timeout(Duration::from_secs(5)),
        Ok(Joined {
            files: Vec::new(),
            token: Some("token-2".to_owned()),
        })
    );
    let owner = claim(Some(dir.path()), Path::new(ROOT), &[], None);
    assert!(matches!(owner, Claim::Own(_)), "{owner:?}");
}
