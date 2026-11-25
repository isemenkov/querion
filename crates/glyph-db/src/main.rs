//! `glyph-db`, the process Glyph starts for database work: the drivers
//! run here, so their crash or a huge result is not the editor's. Speaks
//! `glyph_db_protocol` over stdin and stdout and ends with its stdin. It
//! installs no logger, as drivers log statements.

mod session;
mod sqlite;

use std::io::{self, Read, Write};
use std::panic::{self, Location};
use std::process;
use std::sync::mpsc;
use std::thread;

use glyph_db_protocol::{Framer, FromHelper, ToHelper, decode};

use session::{Out, Sessions};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const READ_CHUNK: usize = 64 * 1024;

fn main() {
    // Says the place only: a message may quote a statement or a value.
    panic::set_hook(Box::new(|info| eprintln!("{}", place(info.location()))));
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
    let code = match read(&mut io::stdin().lock(), &Out::new(frames)) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("{message}");
            2
        }
    };
    // A session may be busy in a driver; it is not waited for.
    process::exit(code);
}

fn place(location: Option<&Location<'_>>) -> String {
    match location {
        Some(at) => format!("panicked at {}:{}:{}", at.file(), at.line(), at.column()),
        None => "panicked".to_owned(),
    }
}

/// Carries out Glyph's messages until stdin ends.
fn read(stdin: &mut impl Read, out: &Out) -> Result<(), String> {
    let mut framer = Framer::new();
    let mut buffer = vec![0; READ_CHUNK];
    let mut sessions = None;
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
        while let Some(payload) = framer.next_frame().map_err(|err| err.to_string())? {
            let message: ToHelper = decode(&payload).map_err(|err| err.to_string())?;
            match (message, &mut sessions) {
                (ToHelper::Hello { version }, None) => {
                    out.send(&FromHelper::Hello {
                        version: VERSION.to_owned(),
                    });
                    if version != VERSION {
                        refused = true;
                        break;
                    }
                    sessions = Some(Sessions::new(out.clone(), sqlite::serve));
                }
                (_, None) => return Err("the first message is not a hello".to_owned()),
                (message, Some(sessions)) => sessions.take(message),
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
