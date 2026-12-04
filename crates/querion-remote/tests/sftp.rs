use std::io;

use proptest::prelude::*;
use querion_remote::{
    Attrs, DecodeError, Entry, Extensions, Framer, OpenFlags, Reply, Request, Status, StatusCode,
    VERSION, decode_init, decode_reply, decode_request, decode_version, encode_init, encode_reply,
    encode_request, encode_version, parse_limits,
};

fn payload(packet: &[u8]) -> Vec<u8> {
    let mut framer = Framer::new();
    framer.feed(packet);
    let payload = framer
        .next_packet()
        .unwrap_or_else(|err| panic!("{err:?}"))
        .unwrap_or_else(|| panic!("no packet"));
    assert_eq!(framer.next_packet(), Ok(None));
    payload
}

#[test]
fn init_asks_for_version_3() {
    assert_eq!(encode_init(), [0, 0, 0, 5, 1, 0, 0, 0, 3]);
    assert_eq!(decode_init(&payload(&encode_init())), Ok(VERSION));
}

#[test]
fn version_lists_the_known_extensions() {
    let packet = encode_version(
        3,
        &[
            (b"posix-rename@openssh.com".to_vec(), b"1".to_vec()),
            (b"hardlink@openssh.com".to_vec(), b"1".to_vec()),
            (b"fsync@openssh.com".to_vec(), b"1".to_vec()),
        ],
    );
    assert_eq!(
        decode_version(&payload(&packet)),
        Ok((
            3,
            Extensions {
                posix_rename: true,
                fsync: true,
                limits: false,
            }
        ))
    );
    assert_eq!(
        decode_version(&payload(&encode_version(3, &[]))),
        Ok((3, Extensions::default()))
    );
}

#[test]
fn each_known_extension_is_read_alone() {
    let only = |name: &[u8]| {
        let packet = encode_version(3, &[(name.to_vec(), b"1".to_vec())]);
        decode_version(&payload(&packet)).map(|(_, extensions)| extensions)
    };
    let none = Extensions::default();
    assert_eq!(
        only(b"fsync@openssh.com"),
        Ok(Extensions {
            fsync: true,
            ..none
        })
    );
    assert_eq!(
        only(b"limits@openssh.com"),
        Ok(Extensions {
            limits: true,
            ..none
        })
    );
    assert_eq!(only(b"statvfs@openssh.com"), Ok(none));
}

#[test]
fn a_status_without_message_still_decodes() {
    let bytes = [101, 0, 0, 0, 7, 0, 0, 0, 2];
    assert_eq!(
        decode_reply(&bytes),
        Ok((
            7,
            Reply::Status(Status {
                code: StatusCode::NoSuchFile,
                message: String::new(),
            })
        ))
    );
}

#[test]
fn bad_payloads_are_refused() {
    assert_eq!(decode_reply(&[]), Err(DecodeError::Short));
    assert_eq!(
        decode_reply(&[99, 0, 0, 0, 1]),
        Err(DecodeError::UnknownType(99))
    );
    assert_eq!(
        decode_reply(&[102, 0, 0, 0, 1, 0, 0, 0, 9, 1]),
        Err(DecodeError::Short)
    );
    assert_eq!(
        decode_reply(&[102, 0, 0, 0, 1, 0, 0, 0, 0, 1]),
        Err(DecodeError::Trailing(1))
    );
    assert_eq!(
        decode_init(&[2, 0, 0, 0, 3]),
        Err(DecodeError::UnknownType(2))
    );
    assert_eq!(
        decode_version(&[1, 0, 0, 0, 3]),
        Err(DecodeError::UnknownType(1))
    );
}

#[test]
fn decode_errors_say_what_is_wrong() {
    let cases = [
        (DecodeError::Short, "sftp packet ends early"),
        (DecodeError::UnknownType(99), "unknown sftp packet type 99"),
        (DecodeError::Trailing(2), "sftp packet has 2 bytes too many"),
        (DecodeError::BadText, "sftp packet text is not UTF-8"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn limits_are_four_numbers() {
    let mut data = Vec::new();
    for n in [262_144u64, 261_120, 261_120, 0] {
        data.extend_from_slice(&n.to_be_bytes());
    }
    let limits = parse_limits(&data).unwrap();
    assert_eq!(
        (limits.packet, limits.read, limits.write, limits.handles),
        (262_144, 261_120, 261_120, 0)
    );
    assert_eq!(parse_limits(&data[..31]), Err(DecodeError::Short));
}

#[test]
fn status_codes_map_to_error_kinds() {
    let cases = [
        (StatusCode::NoSuchFile, io::ErrorKind::NotFound),
        (
            StatusCode::PermissionDenied,
            io::ErrorKind::PermissionDenied,
        ),
        (StatusCode::OpUnsupported, io::ErrorKind::Unsupported),
        (StatusCode::Eof, io::ErrorKind::UnexpectedEof),
        (StatusCode::BadMessage, io::ErrorKind::InvalidData),
        (StatusCode::ConnectionLost, io::ErrorKind::ConnectionAborted),
        (StatusCode::NoConnection, io::ErrorKind::ConnectionAborted),
        (StatusCode::Failure, io::ErrorKind::Other),
        (StatusCode::Other(42), io::ErrorKind::Other),
    ];
    for (code, kind) in cases {
        assert_eq!(code.kind(), kind, "{code:?}");
        assert_eq!(StatusCode::from_u32(code.to_u32()), code);
    }
    let error = Status {
        code: StatusCode::PermissionDenied,
        message: "nope".into(),
    }
    .into_error();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), "nope");
    let bare = Status {
        code: StatusCode::NoSuchFile,
        message: String::new(),
    }
    .into_error();
    assert_eq!(bare.kind(), io::ErrorKind::NotFound);
}

#[test]
fn mode_bits_tell_the_file_type() {
    assert!(Attrs::mode(0o100_644).is_regular());
    assert!(Attrs::mode(0o040_755).is_dir());
    assert!(Attrs::mode(0o120_777).is_symlink());
    assert!(!Attrs::default().is_regular());
    let file = Attrs::mode(0o100_644);
    assert!(!file.is_dir());
    assert!(!file.is_symlink());
    assert_eq!(OpenFlags::READ.with(OpenFlags::READ), OpenFlags::READ);
    assert_eq!(
        OpenFlags::WRITE
            .with(OpenFlags::CREAT)
            .with(OpenFlags::EXCL),
        OpenFlags(0x2a)
    );
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..12)
}

fn attrs() -> impl Strategy<Value = Attrs> {
    (
        proptest::option::of(any::<u64>()),
        proptest::option::of(any::<(u32, u32)>()),
        proptest::option::of(any::<u32>()),
        proptest::option::of(any::<(u32, u32)>()),
        proptest::collection::vec((bytes(), bytes()), 0..3),
    )
        .prop_map(|(size, uid_gid, permissions, times, extended)| Attrs {
            size,
            uid_gid,
            permissions,
            times,
            extended,
        })
}

fn requests() -> impl Strategy<Value = Request> {
    prop_oneof![
        (bytes(), any::<u32>(), attrs()).prop_map(|(path, flags, attrs)| Request::Open {
            path,
            flags: OpenFlags(flags),
            attrs
        }),
        bytes().prop_map(|handle| Request::Close { handle }),
        (bytes(), any::<u64>(), any::<u32>()).prop_map(|(handle, offset, len)| Request::Read {
            handle,
            offset,
            len
        }),
        (bytes(), any::<u64>(), bytes()).prop_map(|(handle, offset, data)| Request::Write {
            handle,
            offset,
            data
        }),
        bytes().prop_map(|path| Request::Lstat { path }),
        bytes().prop_map(|handle| Request::Fstat { handle }),
        (bytes(), attrs()).prop_map(|(path, attrs)| Request::Setstat { path, attrs }),
        (bytes(), attrs()).prop_map(|(handle, attrs)| Request::Fsetstat { handle, attrs }),
        bytes().prop_map(|path| Request::Opendir { path }),
        bytes().prop_map(|handle| Request::Readdir { handle }),
        bytes().prop_map(|path| Request::Remove { path }),
        (bytes(), attrs()).prop_map(|(path, attrs)| Request::Mkdir { path, attrs }),
        bytes().prop_map(|path| Request::Rmdir { path }),
        bytes().prop_map(|path| Request::Realpath { path }),
        bytes().prop_map(|path| Request::Stat { path }),
        (bytes(), bytes()).prop_map(|(from, to)| Request::Rename { from, to }),
        bytes().prop_map(|path| Request::Readlink { path }),
        (bytes(), bytes()).prop_map(|(from, to)| Request::PosixRename { from, to }),
        bytes().prop_map(|handle| Request::Fsync { handle }),
        Just(Request::Limits),
    ]
}

fn replies() -> impl Strategy<Value = Reply> {
    prop_oneof![
        (any::<u32>(), "[a-z ]{0,10}").prop_map(|(code, message)| Reply::Status(Status {
            code: StatusCode::from_u32(code),
            message
        })),
        bytes().prop_map(Reply::Handle),
        bytes().prop_map(Reply::Data),
        proptest::collection::vec((bytes(), bytes(), attrs()), 0..4).prop_map(|entries| {
            Reply::Name(
                entries
                    .into_iter()
                    .map(|(name, long_name, attrs)| Entry {
                        name,
                        long_name,
                        attrs,
                    })
                    .collect(),
            )
        }),
        attrs().prop_map(Reply::Attrs),
        bytes().prop_map(Reply::Extended),
    ]
}

proptest! {
    #[test]
    fn requests_round_trip(id in any::<u32>(), request in requests()) {
        prop_assert_eq!(decode_request(&payload(&encode_request(id, &request))), Ok((id, request)));
    }

    #[test]
    fn replies_round_trip(id in any::<u32>(), reply in replies()) {
        prop_assert_eq!(decode_reply(&payload(&encode_reply(id, &reply))), Ok((id, reply)));
    }
}
