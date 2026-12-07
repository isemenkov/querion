use std::env;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, warn};
use querion_config::Databases;
use querion_editor::{Place, Request};

use crate::config_files;
use crate::paths;
use crate::ssh::config as ssh_config;

use super::{App, HELPER_EXIT_WAIT, Outcome};
use crate::database::DatabaseDone;

impl App {
    /// Opens `databases.toml`, made on a worker when there is none.
    pub(super) fn make_databases(&mut self) {
        let Some(dir) = self.config.dir.clone() else {
            self.editor.set_message("no config dir");
            return;
        };
        let started = self.workers.blocking(
            move || Outcome::DatabasesMade(config_files::make_databases(&dir)),
            |message| Outcome::DatabasesMade(Err(message)),
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Looks up on a worker where the export typed as `path` goes.
    pub(super) fn check_export_path(&mut self, id: u64, path: PathBuf, base: Option<PathBuf>) {
        let home = env::var_os("HOME");
        let started = self.workers.blocking(
            move || Outcome::ExportPath {
                id,
                checked: paths::export_target(&path, base.as_deref(), home.as_deref()),
            },
            move |message| Outcome::ExportPath {
                id,
                checked: Err(message),
            },
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Makes the console file at `path` when missing, then opens it.
    pub(super) fn make_console(&mut self, path: PathBuf) {
        let started = self.workers.blocking(
            move || Outcome::ConsoleMade(config_files::make_console(&path)),
            |message| Outcome::ConsoleMade(Err(message)),
        );
        if let Err(message) = started {
            self.editor.set_message(message);
        }
    }

    /// Reads the `.env` file at `path` on a worker for the connection
    /// form.
    pub(super) fn read_env(&mut self, id: u64, path: PathBuf) {
        let started = self.workers.blocking(
            move || Outcome::EnvRead {
                id,
                read: crate::database::env::read(&path),
            },
            move |message| Outcome::EnvRead {
                id,
                read: Err(message),
            },
        );
        if let Err(message) = started {
            self.editor.database_env_read(id, Err(message));
        }
    }

    /// Reads the hosts of the ssh config on a worker for the prompt of
    /// read `seq`; one that fails offers none.
    pub(super) fn read_ssh_hosts(&self, seq: u64) {
        let home = env::var_os("HOME").map(PathBuf::from);
        let started = self.workers.blocking(
            move || Outcome::SshHosts {
                seq,
                hosts: ssh_config::hosts(home.as_deref(), Path::new(ssh_config::SYSTEM)),
            },
            move |message| {
                debug!("cannot read the ssh hosts: {message}");
                Outcome::SshHosts {
                    seq,
                    hosts: Vec::new(),
                }
            },
        );
        if let Err(message) = started {
            debug!("{message}");
        }
    }

    /// Writes `edit` into `databases.toml` on a worker, then reads the file
    /// as a reload does. Refused while this Querion has unsaved changes to it.
    pub(super) fn edit_databases(
        &mut self,
        id: u64,
        edit: querion_config::DatabaseEdit,
        done: String,
    ) {
        let Some(dir) = self.config.dir.clone() else {
            self.editor
                .database_edited(id, None, "no config dir".to_owned());
            return;
        };
        let path = dir.join(config_files::DATABASES_FILE);
        if crate::database::edit::unsaved(&self.editor, &path) {
            self.editor
                .database_edited(id, None, "databases.toml has unsaved changes".to_owned());
            return;
        }
        let previous = self.editor.databases().clone();
        let started = self.workers.blocking(
            move || {
                let read = crate::database::edit::write(&path, &edit).map(|()| {
                    let mut problems = Vec::new();
                    let databases = config_files::load_databases(&dir, &previous, &mut problems);
                    (databases, problems)
                });
                Outcome::DatabasesEdited { id, read, done }
            },
            move |message| Outcome::DatabasesEdited {
                id,
                read: Err(message),
                done: String::new(),
            },
        );
        if let Err(message) = started {
            self.editor.database_edited(id, None, message);
        }
    }

    pub(super) fn databases_edited(
        &mut self,
        id: u64,
        read: Result<(Databases, Vec<String>), String>,
        done: String,
    ) {
        match read {
            Ok((databases, problems)) => {
                for problem in &problems {
                    warn!("{problem}");
                }
                let message = problems.into_iter().next().unwrap_or(done);
                self.editor.database_edited(id, Some(databases), message);
            }
            Err(message) => self.editor.database_edited(id, None, message),
        }
        self.requests();
        self.redraw_soon();
    }

    pub(super) fn databases_made(&mut self, made: Result<PathBuf, String>) {
        match made {
            Ok(path) => self.open_file(&path, Place::Focused),
            Err(message) => self.editor.set_message(message),
        }
        self.requests();
        self.redraw_soon();
    }

    /// Asks the database helper to exit, waits for it at most
    /// `HELPER_EXIT_WAIT`, then kills the children's process groups.
    pub(super) fn stop_helpers(&mut self) {
        self.database.shutdown();
        let deadline = Instant::now() + HELPER_EXIT_WAIT;
        while self.database.running() && Instant::now() < deadline {
            for outcome in self.workers.take() {
                if let Outcome::Database(done) = outcome {
                    self.database
                        .finished(&mut self.editor, done, Instant::now());
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.groups.kill_all();
    }

    pub(super) fn database_done(&mut self, done: DatabaseDone) {
        self.database
            .finished(&mut self.editor, done, Instant::now());
        self.requests();
        self.redraw_soon();
    }

    pub(super) fn env_read(&mut self, id: u64, read: Result<querion_editor::Answer, String>) {
        self.editor.database_env_read(id, read);
        self.requests();
        self.redraw_soon();
    }

    pub(super) fn database_request(&mut self, request: Request) {
        let home = env::var_os("HOME");
        self.database
            .request(&mut self.editor, &self.workers, request, home.as_deref());
    }
}
