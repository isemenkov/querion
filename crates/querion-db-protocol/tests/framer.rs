use proptest::prelude::*;
use querion_db_protocol::{
    Access, Cell, FrameError, Framer, FromHelper, MAX_FRAME, RunId, SessionId, Sql, Target,
    ToHelper, decode, encode,
};

fn frame<T: serde::Serialize>(message: &T) -> Vec<u8> {
    encode(message).unwrap_or_else(|err| panic!("{err}"))
}

fn next<T: serde::de::DeserializeOwned>(framer: &mut Framer) -> Option<T> {
    framer
        .next_frame()
        .unwrap_or_else(|err| panic!("{err}"))
        .map(|payload| decode(&payload).unwrap_or_else(|err| panic!("{err}")))
}

#[test]
fn a_frame_is_its_length_and_json() {
    let bytes = frame(&ToHelper::More { run: RunId(7) });
    assert_eq!(&bytes[..4], &[0, 0, 0, 18]);
    assert_eq!(&bytes[4..], br#"{"More":{"run":7}}"#);
}

#[test]
fn frames_come_out_whole_however_they_are_split() {
    let sent = [
        ToHelper::Cancel { run: RunId(1) },
        ToHelper::CloseSession {
            session: SessionId(2),
        },
    ];
    let stream: Vec<u8> = sent.iter().flat_map(frame).collect();
    let mut framer = Framer::new();
    framer.feed(&stream);
    assert_eq!(next(&mut framer), Some(sent[0].clone()));
    assert_eq!(next(&mut framer), Some(sent[1].clone()));
    assert_eq!(next::<ToHelper>(&mut framer), None);
    let mut framer = Framer::new();
    let mut got = Vec::new();
    for byte in stream {
        framer.feed(&[byte]);
        got.extend(next::<ToHelper>(&mut framer));
    }
    assert_eq!(got, sent);
}

#[test]
fn a_length_over_the_limit_is_refused() {
    let mut framer = Framer::new();
    let len = u32::try_from(MAX_FRAME).unwrap_or(u32::MAX);
    framer.feed(&len.to_be_bytes());
    assert_eq!(framer.next_frame(), Ok(None));
    let mut framer = Framer::new();
    framer.feed(&(len + 1).to_be_bytes());
    assert_eq!(
        framer.next_frame(),
        Err(FrameError::TooLarge(MAX_FRAME + 1))
    );
}

#[test]
fn frame_errors_say_what_is_wrong() {
    assert_eq!(
        FrameError::TooLarge(67_108_865).to_string(),
        "a message of 67108865 bytes is over 67108864"
    );
    assert_eq!(
        FrameError::Json.to_string(),
        "a message cannot be written as JSON"
    );
}

#[test]
fn an_unreadable_payload_says_where_and_not_what() {
    let err = decode::<ToHelper>(br#"{"Execute":"hunter2"}"#)
        .err()
        .map_or_default(|err| err.to_string());
    assert!(err.starts_with("an unreadable message, at line 1"), "{err}");
    assert!(!err.contains("hunter2"), "{err}");
}

fn cell() -> impl Strategy<Value = Cell> {
    prop_oneof![
        Just(Cell::Null),
        any::<String>().prop_map(|text| Cell::text(text.as_bytes())),
        any::<Vec<u8>>().prop_map(|bytes| Cell::bytes(&bytes)),
    ]
}

fn to_helper() -> impl Strategy<Value = ToHelper> {
    prop_oneof![
        any::<String>().prop_map(|version| ToHelper::Hello { version }),
        (any::<u64>(), any::<String>()).prop_map(|(id, path)| ToHelper::Open {
            session: SessionId(id),
            target: Target::Sqlite { path: path.into() },
            access: Access::default(),
        }),
        (any::<u64>(), any::<u64>(), any::<String>()).prop_map(|(session, run, sql)| {
            ToHelper::Execute {
                session: SessionId(session),
                run: RunId(run),
                sql: Sql(sql),
            }
        }),
        any::<u64>().prop_map(|run| ToHelper::More { run: RunId(run) }),
    ]
}

fn from_helper() -> impl Strategy<Value = FromHelper> {
    prop_oneof![
        (any::<u64>(), any::<String>()).prop_map(|(id, server)| FromHelper::Opened {
            session: SessionId(id),
            server,
        }),
        (
            any::<u64>(),
            prop::collection::vec(prop::collection::vec(cell(), 0..4), 0..4),
            any::<bool>(),
        )
            .prop_map(|(run, rows, more)| FromHelper::Rows {
                run: RunId(run),
                rows,
                more,
            }),
        (any::<u64>(), any::<Option<u64>>(), any::<u64>()).prop_map(
            |(run, affected, elapsed_us)| FromHelper::Done {
                run: RunId(run),
                affected,
                elapsed_us,
            }
        ),
    ]
}

fn through<T: serde::Serialize + serde::de::DeserializeOwned>(sent: &[T], chunk: usize) -> Vec<T> {
    let stream: Vec<u8> = sent.iter().flat_map(frame).collect();
    let mut framer = Framer::new();
    let mut got = Vec::new();
    for bytes in stream.chunks(chunk) {
        framer.feed(bytes);
        while let Some(message) = next(&mut framer) {
            got.push(message);
        }
    }
    got
}

proptest! {
    #[test]
    fn messages_to_the_helper_survive_any_chunks(
        sent in prop::collection::vec(to_helper(), 0..6),
        chunk in 1_usize..64,
    ) {
        prop_assert_eq!(through(&sent, chunk), sent);
    }

    #[test]
    fn messages_from_the_helper_survive_any_chunks(
        sent in prop::collection::vec(from_helper(), 0..6),
        chunk in 1_usize..64,
    ) {
        prop_assert_eq!(through(&sent, chunk), sent);
    }

    #[test]
    fn random_bytes_never_panic(bytes in any::<Vec<u8>>()) {
        let mut framer = Framer::new();
        framer.feed(&bytes);
        while let Ok(Some(payload)) = framer.next_frame() {
            decode::<ToHelper>(&payload).ok();
            decode::<FromHelper>(&payload).ok();
        }
    }
}
