//! `A-f` in the connection form: the database servers listening on the
//! form's ssh host, or on this machine, and the containers holding one
//! there, in a picker whose row fills the form.

use querion_config::Engine;
use querion_config::discover::Listener;
use querion_config::docker::Running;

use super::one_line;
use crate::editor::Editor;
use crate::picker::{self, CellStyle, Item, PickerKind, Target};
use crate::request::Request;
use crate::window::WindowId;

/// A server found, as a picker row holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Listener(Listener),
    Container {
        running: Running,
        engine: Engine,
        /// Docker's context when its daemon is not on the host's socket.
        context: Option<String>,
    },
}

type Containers = (Vec<Running>, Option<String>);

/// The lookup of the last `A-f`.
#[derive(Debug, Clone, Default)]
pub(crate) struct DiscoverState {
    search: Option<Search>,
}

#[derive(Debug, Clone)]
struct Search {
    window: WindowId,
    /// The host as said: the ssh host's name, or this machine.
    host: String,
    listening: Waiting<Vec<Listener>>,
    containers: Waiting<Containers>,
}

#[derive(Debug, Clone)]
enum Waiting<T> {
    Job(u64),
    Done(Result<T, String>),
}

impl<T> Waiting<T> {
    const fn is(&self, job: u64) -> bool {
        matches!(self, Self::Job(of) if *of == job)
    }
}

impl Editor {
    /// `A-f`: looks for the servers where the form's ssh host is.
    pub(crate) fn find_servers(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        if form.saving {
            let message = format!("{} is being saved", form.name());
            self.set_message(message);
            return;
        }
        let ssh = form.ssh().to_owned();
        let host = if ssh.is_empty() {
            "this machine".to_owned()
        } else {
            match querion_config::ssh_target(&ssh) {
                Ok(target) => target.host,
                Err(why) => {
                    self.set_message(format!("ssh: {why}"));
                    return;
                }
            }
        };
        let ssh = (!ssh.is_empty()).then_some(ssh);
        let listening = self.discover_job();
        let containers = self.discover_job();
        self.database.discover.search = Some(Search {
            window: self.window.id,
            host,
            listening: Waiting::Job(listening),
            containers: Waiting::Job(containers),
        });
        self.requests.push(Request::DatabaseListening {
            job: listening,
            ssh: ssh.clone(),
        });
        self.requests.push(Request::DatabaseDockerList {
            job: containers,
            ssh,
        });
    }

    /// The servers listening found for `job`, or why none were read.
    pub fn database_listening(&mut self, job: u64, result: Result<Vec<Listener>, String>) {
        if !self.end_discover_job(job) {
            return;
        }
        if let Some(search) = &mut self.database.discover.search
            && search.listening.is(job)
        {
            search.listening = Waiting::Done(result);
        }
        self.servers_found();
    }

    /// The containers listed for `job` of `A-f`.
    pub(super) fn containers_found(&mut self, job: u64, result: Result<Containers, String>) {
        if let Some(search) = &mut self.database.discover.search
            && search.containers.is(job)
        {
            search.containers = Waiting::Done(result);
        }
        self.servers_found();
    }

    /// Once both lookups answered: the picker of what they found, over
    /// the form when it still shows, and why a lookup failed.
    fn servers_found(&mut self) {
        let Some(search) = self.database.discover.search.take() else {
            return;
        };
        let (Waiting::Done(listening), Waiting::Done(containers)) =
            (&search.listening, &search.containers)
        else {
            self.database.discover.search = Some(search);
            return;
        };
        let (listening, containers) = (listening.clone(), containers.clone());
        self.in_window(search.window, |editor| {
            editor.show_servers(&search.host, listening, containers);
        });
    }

    fn show_servers(
        &mut self,
        host: &str,
        listening: Result<Vec<Listener>, String>,
        containers: Result<Containers, String>,
    ) {
        let form_shown =
            self.window.form.is_some()
                && self.window.picker.as_ref().is_some_and(|picker| {
                    matches!(picker.kind(), PickerKind::ConnectionForm { .. })
                });
        if !form_shown {
            return;
        }
        let mut found: Vec<Found> = Vec::new();
        let mut problems: Vec<String> = Vec::new();
        let unread = match listening {
            Ok(listeners) => {
                found.extend(listeners.into_iter().map(Found::Listener));
                None
            }
            Err(why) => Some(why),
        };
        match containers {
            Ok((running, context)) => {
                found.extend(running.into_iter().filter_map(|running| {
                    let engine = running.engine()?;
                    Some(Found::Container {
                        running,
                        engine,
                        context: context.clone(),
                    })
                }));
            }
            Err(why) => problems.push(format!("containers not listed: {why}")),
        }
        if found.is_empty() {
            problems.splice(0..0, unread);
            problems.insert(0, format!("no database servers found on {host}"));
            self.set_message(problems.join("; "));
            return;
        }
        if let Some(why) = unread {
            problems.insert(0, format!("{why}; only containers are listed"));
        }
        let rows: picker::Items = found.into_iter().map(row).collect();
        self.open_picker(
            PickerKind::Servers {
                host: host.to_owned(),
            },
            rows,
            false,
        );
        if !problems.is_empty() {
            self.set_message(problems.join("; "));
        }
    }

    /// A server chosen: the form takes it and comes back.
    pub(crate) fn server_picked(&mut self, found: &Found) {
        if let Some(form) = &mut self.window.form {
            match found {
                Found::Listener(listener) => form.take_listener(listener),
                Found::Container {
                    running,
                    engine,
                    context,
                } => form.take_container(running, *engine, context.as_deref()),
            }
        }
        self.show_form();
    }
}

fn row(found: Found) -> Item {
    let (engine, place, image) = match &found {
        Found::Listener(listener) => (listener.engine, listener.at.to_string(), String::new()),
        Found::Container {
            running, engine, ..
        } => (
            *engine,
            format!("container {}", running.container()),
            running.image.clone(),
        ),
    };
    Item::new(
        [
            picker::Cell::new(engine.name(), CellStyle::Dim, true),
            picker::Cell::matched(one_line(&place)),
            picker::Cell::new(one_line(&image), CellStyle::Dim, true),
        ],
        Target::Server(Box::new(found)),
    )
}
