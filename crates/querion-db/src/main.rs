//! `querion-db`, the process Querion starts for database work: the drivers
//! run here, so their crash or a huge result is not the editor's. Speaks
//! `querion_db_protocol` over stdin and stdout and ends with its stdin. It
//! installs no logger, as drivers log statements.

mod answers;
mod apply;
mod bridge;
mod engine;
mod export;
mod introspect;
mod mysql;
mod postgres;
mod secret;
mod session;
mod sqlite;
mod tls;
mod ways;

#[cfg(test)]
#[path = "../tests/server.rs"]
#[allow(dead_code, reason = "shared with the helper's tests")]
mod test_server;

use std::io::{self, Read, Write};
use std::panic::{self, Location};
use std::process;
use std::sync::mpsc;
use std::thread;

use querion_db_protocol::{Access, Framer, FromHelper, Target, ToHelper, decode};
use zeroize::{Zeroize, Zeroizing};

use secret::keyring::{Desktop, Keyring};
use session::{Mailbox, Out, Sessions};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const READ_CHUNK: usize = 64 * 1024;

fn main() {
    hide_panic_messages();
    let (frames, written) = mpsc::channel::<Vec<u8>>();
    let writer = thread::Builder::new()
        .name("writer".to_owned())
        .spawn(move || {
            let mut stdout = io::stdout().lock();
            for frame in written {
                if stdout
                    .write_all(&frame)
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    process::exit(1);
                }
            }
        });
    if let Err(err) = writer {
        eprintln!("cannot start the writer thread: {err}");
        process::exit(1);
    }
    let out = Out::new(frames);
    let sessions = Sessions::new(out.clone(), Keyring::new(Desktop), serve);
    let code = match read(&mut io::stdin().lock(), &out, sessions) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            2
        }
    };
    // A session may be busy in a driver; it is not waited for.
    process::exit(code);
}

fn serve(target: &Target, access: Access, mailbox: &Mailbox) {
    match target {
        Target::Sqlite { path } => sqlite::serve(path, access, mailbox),
        Target::Postgres(server) => postgres::serve(server, access, mailbox),
        Target::Mysql(server) => mysql::serve(server, access, mailbox),
    }
}

/// A panic says its place only: its message may quote a statement, a
/// value or a password.
fn hide_panic_messages() {
    panic::set_hook(Box::new(|info| eprintln!("{}", place(info.location()))));
}

fn place(location: Option<&Location<'_>>) -> String {
    match location {
        Some(at) => format!("panicked at {}:{}:{}", at.file(), at.line(), at.column()),
        None => "panicked".to_owned(),
    }
}

/// Carries out Querion's messages until stdin ends.
fn read<S>(stdin: &mut impl Read, out: &Out, mut sessions: Sessions<S>) -> Result<(), String>
where
    S: Fn(&Target, Access, &Mailbox) + Clone + Send + 'static,
{
    let mut framer = Framer::wiping();
    // As large as to be read into past the buffer of stdin, which nothing
    // wipes.
    let mut buffer = Zeroizing::new(vec![0; READ_CHUNK]);
    let mut greeted = false;
    let mut refused = false;
    loop {
        let n = match stdin.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(format!("cannot read stdin: {err}")),
        };
        if refused {
            continue;
        }
        framer.feed(&buffer[..n]);
        buffer[..n].zeroize();
        while let Some(payload) = framer.next_frame().map_err(|err| err.to_string())? {
            let payload = Zeroizing::new(payload);
            let message: ToHelper = decode(&payload).map_err(|err| err.to_string())?;
            match (message, greeted) {
                (ToHelper::Hello { version }, false) => {
                    out.send(&FromHelper::Hello {
                        version: VERSION.to_owned(),
                    });
                    if version != VERSION {
                        refused = true;
                        break;
                    }
                    greeted = true;
                }
                (_, false) => return Err("the first message is not a hello".to_owned()),
                (message, true) => sessions.take(message),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_says_its_place_and_nothing_else() {
        let here = Location::caller();
        assert_eq!(
            place(Some(here)),
            format!(
                "panicked at {}:{}:{}",
                here.file(),
                here.line(),
                here.column()
            )
        );
        assert_eq!(place(None), "panicked");
    }
}
