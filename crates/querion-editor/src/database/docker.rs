//! `database_docker`: the running containers that hold a database, to
//! connect to without a connection of `databases.toml`, and
//! `database_docker_save`: such a connection, into the form to keep.

use std::collections::BTreeMap;
use std::path::Path;

use querion_config::docker::{Container, Docker, Running};
use querion_config::{CommitMode, Connection, Engine, Place, Server};
use querion_db_protocol::SessionId;

use super::{NewSession, Purpose, access_of, dialect_of, form, one_line};
use crate::editor::Editor;
use crate::picker::{self, CellStyle, Item, PickerKind, Target};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;
use crate::window::WindowId;

/// The listings and reads asked of docker, and the connections made.
#[derive(Debug, Clone, Default)]
pub(crate) struct DockerState {
    jobs: BTreeMap<u64, Job>,
    next: u64,
    /// The connection each session opened from the picker has.
    made: BTreeMap<SessionId, Connection>,
    /// The container a user is being asked for.
    asking: Option<Pending>,
}

#[derive(Debug, Clone)]
enum Job {
    List {
        window: WindowId,
    },
    /// Whether `host`, of the form's `.env` import, is a service of the
    /// project's compose containers.
    Env {
        window: WindowId,
        host: String,
    },
    Account {
        window: WindowId,
        picked: Box<Picked>,
    },
}

/// A container of the picker, with what it was listed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    running: Running,
    engine: Engine,
    context: Option<String>,
    ssh: Option<String>,
}

#[derive(Debug, Clone)]
struct Pending {
    window: WindowId,
    picked: Picked,
    database: Option<String>,
}

impl DockerState {
    /// A session ended: what it was made from goes.
    pub(crate) fn forget(&mut self, session: SessionId) {
        self.made.remove(&session);
    }

    pub(crate) fn forget_all(&mut self) {
        self.made.clear();
    }
}

/// Whether `place` is a server in a container.
pub(crate) fn in_docker(place: &Place) -> bool {
    matches!(place, Place::Server(server) if server.docker.is_some())
}

impl Editor {
    /// The ssh host docker runs on: the project's, in a remote Querion.
    fn docker_ssh(&self) -> Option<String> {
        self.current_project_at().target
    }

    fn docker_job(&mut self, job: Job) -> u64 {
        let state = &mut self.database.docker;
        state.next += 1;
        state.jobs.insert(state.next, job);
        state.next
    }

    /// `database_docker`: lists the running containers that hold a
    /// database.
    pub(crate) fn docker_picker(&mut self) {
        let ssh = self.docker_ssh();
        let job = self.docker_job(Job::List {
            window: self.window.id,
        });
        self.requests.push(Request::DatabaseDockerList { job, ssh });
    }

    /// The containers listed for `job`, and the context when the daemon
    /// is not on this machine; or why not.
    pub fn database_docker_listed(
        &mut self,
        job: u64,
        result: Result<(Vec<Running>, Option<String>), String>,
    ) {
        let window = match self.database.docker.jobs.remove(&job) {
            Some(Job::List { window }) => window,
            Some(Job::Env { window, host }) => {
                if let Ok((running, _)) = result {
                    self.in_window(window, |editor| editor.offer_compose(&host, &running));
                }
                return;
            }
            _ => return,
        };
        self.in_window(window, |editor| match result {
            Err(why) => editor.set_message(format!("containers not listed: {why}")),
            Ok((running, _)) if running.is_empty() => {
                editor.set_message("no running container holds a database");
            }
            Ok((running, context)) => editor.open_containers(running, context),
        });
    }

    /// After a `.env` import of `host` into the form: asks docker whether
    /// it is a service of the project's compose containers.
    pub(crate) fn check_env_host(&mut self, host: &str) {
        if host.is_empty() || host.starts_with('/') || host.parse::<std::net::IpAddr>().is_ok() {
            return;
        }
        let ssh = self.docker_ssh();
        let job = self.docker_job(Job::Env {
            window: self.window.id,
            host: host.to_owned(),
        });
        self.requests.push(Request::DatabaseDockerList { job, ssh });
    }

    /// Takes `compose` in place of the form's host when `host` is a
    /// service of the project's compose containers.
    fn offer_compose(&mut self, host: &str, running: &[Running]) {
        let root = self.current_project_at().root;
        let service = running.iter().find(|running| {
            running.service == host
                && !running.working_dir.is_empty()
                && Path::new(&running.working_dir).starts_with(&root)
        });
        let Some(service) = service else {
            return;
        };
        let Some(form) = &mut self.window.form else {
            return;
        };
        if form.saving || form.host() != host {
            return;
        }
        let compose = service.container().to_string();
        form.set_compose(&compose);
        self.refresh_form();
        self.set_message(format!(
            "{host} is a service of the project's containers: compose = {compose}; empty it to keep the host"
        ));
    }

    fn open_containers(&mut self, mut running: Vec<Running>, context: Option<String>) {
        let root = self.current_project_at().root;
        let ours = |running: &Running| {
            self.project_name().is_some()
                && !running.working_dir.is_empty()
                && Path::new(&running.working_dir).starts_with(&root)
        };
        running.sort_by_key(|running| !ours(running));
        let ssh = self.docker_ssh();
        let rows: picker::Items = running
            .into_iter()
            .filter_map(|running| {
                let engine = running.engine()?;
                let mut cells = vec![
                    picker::Cell::matched(one_line(&running.container().to_string())),
                    picker::Cell::new(engine.name(), CellStyle::Dim, true),
                    picker::Cell::new(one_line(&running.image), CellStyle::Dim, true),
                    picker::Cell::new(one_line(running.health()), CellStyle::Dim, false),
                ];
                cells.push(picker::Cell::new(
                    one_line(context.as_deref().unwrap_or_default()),
                    CellStyle::Dim,
                    false,
                ));
                let picked = Picked {
                    running,
                    engine,
                    context: context.clone(),
                    ssh: ssh.clone(),
                };
                Some(Item::new(cells, Target::Container(Box::new(picked))))
            })
            .collect();
        self.open_picker(PickerKind::Containers { context }, rows, false);
    }

    /// A connection or container chosen in a picker of `kind`.
    pub(crate) fn database_target(&mut self, kind: &PickerKind, target: Target) {
        match target {
            Target::Connection(name) => self.connection_chosen(kind, &name),
            Target::Container(picked) => self.container_picked(*picked),
            _ => {}
        }
    }

    /// A container chosen in the picker: the connection of
    /// `databases.toml` on it, else one made from its variables.
    fn container_picked(&mut self, picked: Picked) {
        self.close_picker();
        let container = picked.running.container();
        let configured = self.database.connections.iter().find(|connection| {
            matches!(&connection.place, Place::Server(server)
                if server.ssh == picked.ssh
                    && server.docker.as_ref().is_some_and(|docker| docker.container == container))
        });
        if let Some(connection) = configured {
            let name = connection.name.clone();
            self.connect(&name);
            return;
        }
        let (id, engine, ssh) = (picked.running.id.clone(), picked.engine, picked.ssh.clone());
        let job = self.docker_job(Job::Account {
            window: self.window.id,
            picked: Box::new(picked),
        });
        self.requests.push(Request::DatabaseDockerAccount {
            job,
            id,
            engine,
            ssh,
        });
    }

    /// The user and database the variables of the container of `job`
    /// name, or why they were not read.
    pub fn database_docker_account(
        &mut self,
        job: u64,
        result: Result<(Option<String>, Option<String>), String>,
    ) {
        let Some(Job::Account { window, picked }) = self.database.docker.jobs.remove(&job) else {
            return;
        };
        self.in_window(window, |editor| match result {
            Err(why) => editor.set_message(format!("{} not read: {why}", picked.running.name())),
            Ok((Some(user), database)) => editor.connect_container(&picked, user, database),
            Ok((None, database)) => {
                let label = format!("user in {}: ", picked.running.container());
                editor.database.docker.asking = Some(Pending {
                    window,
                    picked: *picked,
                    database,
                });
                editor.open_prompt(Prompt::new(PromptKind::ContainerUser, label));
            }
        });
    }

    /// The user typed for the container asked about.
    pub(crate) fn accept_container_user(&mut self, line: &str) {
        let Some(pending) = self.database.docker.asking.take() else {
            return;
        };
        let user = line.trim();
        if user.is_empty() || pending.window != self.window.id {
            return;
        }
        self.connect_container(&pending.picked, user.to_owned(), pending.database);
    }

    fn connect_container(&mut self, picked: &Picked, user: String, database: Option<String>) {
        let container = picked.running.container();
        let base = match &container {
            Container::Compose { service, .. } => service.clone(),
            Container::Name(name) => name.clone(),
        };
        let connection = Connection {
            name: form::free_name(&base, &self.database.connections),
            place: Place::Server(Server {
                engine: picked.engine,
                host: container.host().to_owned(),
                port: picked.engine.default_port(),
                user,
                database,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                ssh: picked.ssh.clone(),
                docker: Some(Box::new(Docker {
                    container,
                    context: picked.context.clone(),
                    password: true,
                })),
            }),
            read_only: false,
            commit: CommitMode::Manual,
            projects: None,
        };
        let session = self.database.add_session(NewSession {
            name: connection.name.clone(),
            window: self.window.id,
            connection: None,
            owner: None,
            access: access_of(&connection),
            dialect: dialect_of(&connection),
            purpose: Purpose::User,
        });
        if let Some(open) = self.database.session_mut(session) {
            open.place = Some(connection.place.clone());
        }
        self.database
            .docker
            .made
            .insert(session, connection.clone());
        self.requests.push(Request::DatabaseConnect {
            session,
            connection,
        });
    }

    /// `database_docker_save`: the connection of the focused console's
    /// session, else the newest made from the picker, in the form, bound
    /// to this project, to save.
    pub(crate) fn save_docker(&mut self) {
        let document = self.focused_view().document;
        let focused = self
            .binding_of(document)
            .and_then(|binding| binding.session)
            .filter(|session| self.database.docker.made.contains_key(session));
        let newest = || {
            self.database
                .sessions
                .iter()
                .rev()
                .find(|session| self.database.docker.made.contains_key(&session.id))
                .map(|session| session.id)
        };
        let Some(connection) = focused
            .or_else(newest)
            .and_then(|session| self.database.docker.made.get(&session))
            .cloned()
        else {
            self.set_message("no connection made by database_docker is open");
            return;
        };
        let mut connection = connection;
        connection.name = form::free_name(&connection.name, &self.database.connections);
        let at = self.current_project_at();
        let project = self.project_name().map(|_| self.project_label(&at));
        let mut form = form::Form::adding(&connection);
        form.set_projects(project.map(|project| vec![project]));
        self.window.form = Some(form);
        self.show_form();
    }
}
