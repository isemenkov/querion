//! The Laravel experiment in the binary: Laravel's language server added
//! to PHP documents, PHP run in the project's compose service, and
//! `exp_laravel_routes`. Removing the experiment removes this module, the
//! `querion-laravel` crate and the calls into them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use log::{info, warn};
use querion_config::{Experiments, LanguageServer, Languages};
use querion_editor::{
    Cell, CellStyle, Command, Context, DocumentId, Editor, EditorError, Location, Request, Scope,
};
use querion_laravel::compose::{self, NoService, Service};
use querion_laravel::{EXPERIMENT, routes};
use querion_lsp::protocol::RawJson;

use crate::lsp::{Groups, Lsp, RootOptions};

/// The command that lists the project's routes.
pub(crate) const ROUTES: &str = "exp_laravel_routes";
/// How long `docker compose config` may take.
const COMPOSE_TIMEOUT: Duration = Duration::from_secs(10);
const NO_SERVER: &str = "no Laravel language server for this file";
const ROUTES_TITLE: &str = "routes";

/// Registers the experiment's commands.
///
/// # Errors
///
/// `DuplicateCommand` if one of their names is taken.
pub(crate) fn register(editor: &mut Editor) -> Result<(), EditorError> {
    editor.register(Command {
        name: ROUTES,
        doc: "Pick a route of the Laravel project and go to its controller method.",
        run: ask_routes,
        scope: Scope::Global,
    })
}

#[allow(clippy::unnecessary_wraps)]
fn ask_routes(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let document = ctx.editor().focused_view().document();
    ctx.request(Request::Run {
        command: ROUTES,
        document,
    });
    Ok(())
}

/// `languages` with Laravel's server added to PHP while the experiment
/// is on.
pub(crate) fn languages(languages: &Languages, experiments: &Experiments) -> Languages {
    if experiments.is_on(EXPERIMENT) {
        querion_laravel::with_server(languages)
    } else {
        languages.clone()
    }
}

/// The experiment's state in the binary: the compose service found for
/// each project root.
#[derive(Debug, Clone)]
pub(crate) struct Laravel {
    php: Arc<PhpInCompose>,
}

impl Laravel {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            php: Arc::new(PhpInCompose {
                groups,
                found: Mutex::new(BTreeMap::new()),
                finding: Mutex::new(()),
            }),
        }
    }

    /// Gives `lsp` the PHP command of each Laravel root while the
    /// experiment is on.
    pub(crate) fn configure(&self, lsp: &mut Lsp, experiments: &Experiments) {
        let on = experiments.is_on(EXPERIMENT);
        lsp.set_root_options(on.then(|| Arc::clone(&self.php) as Arc<dyn RootOptions>));
    }

    /// Carries out `command`, one of the experiment's, for `document`.
    pub(crate) fn run(
        &self,
        lsp: &mut Lsp,
        editor: &mut Editor,
        command: &str,
        document: DocumentId,
    ) {
        if command != ROUTES {
            return;
        }
        let php = Arc::clone(&self.php);
        let asked = lsp.request_raw(
            document,
            querion_laravel::is_server,
            querion_laravel::DATA_METHOD,
            querion_laravel::routes_params(),
            Box::new(move |editor, root, answer| {
                show_routes(editor, root, php.dir(root).as_deref(), answer);
            }),
        );
        if let Err(why) = asked {
            editor.set_message(if why == crate::lsp::NO_SUCH_SERVER {
                NO_SERVER
            } else {
                why
            });
        }
    }
}

fn show_routes(
    editor: &mut Editor,
    root: &Path,
    container: Option<&Path>,
    answer: Result<RawJson, String>,
) {
    let read = answer.and_then(|raw| routes::rows(&raw.0, root, container));
    let (rows, left_out) = match read {
        Ok(read) => read,
        Err(message) => {
            warn!("laravel-lsp routes in {}: {message}", root.display());
            editor.set_message(format!("cannot list the routes: {message}"));
            return;
        }
    };
    if left_out > 0 {
        info!(
            "laravel-lsp routes in {}: {left_out} without a file left out",
            root.display()
        );
    }
    if rows.is_empty() {
        editor.set_message("no routes found");
        return;
    }
    let rows = rows
        .into_iter()
        .map(|route| {
            let cells = vec![
                Cell::new(route.method, CellStyle::Dim, true),
                Cell::new(route.uri, CellStyle::Normal, true),
                Cell::new(route.name.unwrap_or_default(), CellStyle::Normal, true),
                Cell::new(route.action.unwrap_or_default(), CellStyle::Dim, true),
            ];
            let location = Location {
                path: route.path,
                document: None,
                range: None,
                line: route.line,
                column: 0,
                text: None,
            };
            (cells, location)
        })
        .collect();
    editor.open_locations(ROUTES_TITLE, rows);
}

/// What was found of a root's compose project.
#[derive(Debug, Clone)]
enum Found {
    Service(Service),
    None,
}

/// The `phpCommand` of each Laravel root whose compose project has a
/// service with the project in it, found once per root.
#[derive(Debug)]
struct PhpInCompose {
    groups: Groups,
    /// Locked briefly, also on the UI thread.
    found: Mutex<BTreeMap<PathBuf, Found>>,
    /// Held by the worker running `docker compose`, so a root is asked
    /// once while `found` stays free.
    finding: Mutex<()>,
}

impl PhpInCompose {
    fn found(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Found>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the root's project is in its service, when one was found.
    fn dir(&self, root: &Path) -> Option<PathBuf> {
        match self.found().get(root) {
            Some(Found::Service(service)) => Some(service.dir.clone()),
            _ => None,
        }
    }

    /// The service of the compose project in `root`; `None`, logged,
    /// without one.
    fn find(&self, root: &Path) -> Found {
        if !compose::has_compose_file(|file| root.join(file).is_file()) {
            info!(
                "laravel-lsp in {}: no compose file, its own PHP detection runs",
                root.display()
            );
            return Found::None;
        }
        let [program, args @ ..] = compose::CONFIG_COMMAND;
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        let model =
            crate::format::output(program, &args, root, None, &self.groups, COMPOSE_TIMEOUT);
        let picked = model
            .map_err(NoService::Unreadable)
            .and_then(|json| compose::pick(&json, root));
        match picked {
            Ok(service) => {
                info!(
                    "laravel-lsp in {}: PHP runs in compose service {} at {}",
                    root.display(),
                    service.name,
                    service.dir.display()
                );
                if !service.others.is_empty() {
                    info!(
                        "laravel-lsp in {}: {} also have the project, not used",
                        root.display(),
                        service.others.join(", ")
                    );
                }
                Found::Service(service)
            }
            Err(NoService::NotMounted) => {
                info!(
                    "laravel-lsp in {}: no compose service has the project mounted, its own PHP detection runs",
                    root.display()
                );
                Found::None
            }
            Err(NoService::Unreadable(message)) => {
                warn!(
                    "laravel-lsp in {}: cannot read the compose project, its own PHP detection runs: {message}",
                    root.display()
                );
                Found::None
            }
        }
    }
}

impl RootOptions for PhpInCompose {
    fn wants(&self, server: &LanguageServer) -> bool {
        querion_laravel::is_server(server)
    }

    fn options(
        &self,
        _: &LanguageServer,
        root: &Path,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        let cached = || self.found().get(root).cloned();
        let found = cached().unwrap_or_else(|| {
            let _finding = self.finding.lock().unwrap_or_else(PoisonError::into_inner);
            cached().unwrap_or_else(|| {
                let new = self.find(root);
                self.found().insert(root.to_path_buf(), new.clone());
                new
            })
        });
        let Found::Service(service) = found else {
            return None;
        };
        let mut options = serde_json::Map::new();
        options.insert("phpCommand".to_owned(), service.php_command().into());
        Some(options)
    }

    fn forget(&self, root: &Path) {
        self.found().remove(root);
    }
}

#[cfg(test)]
mod tests {
    use querion_config::{EXPERIMENTS, Experiments, Languages};

    use super::*;

    fn experiments(on: bool) -> Experiments {
        let mut experiments = Experiments::none(EXPERIMENTS);
        assert!(experiments.set(EXPERIMENT, on));
        experiments
    }

    #[test]
    fn the_experiment_off_leaves_the_php_servers_as_configured() {
        let builtin = Languages::builtin();
        assert_eq!(languages(&builtin, &experiments(false)), builtin);
        assert_eq!(
            languages(&builtin, &experiments(true)),
            querion_laravel::with_server(&builtin)
        );
        assert_ne!(languages(&builtin, &experiments(true)), builtin);
    }

    #[test]
    fn only_laravel_servers_take_options() {
        let php = Laravel::new(Groups::default()).php;
        assert!(php.wants(&querion_laravel::server_entry()));
        assert!(!php.wants(&LanguageServer::new("intelephense".to_owned(), Vec::new())));
    }

    #[test]
    fn a_root_without_compose_files_runs_no_docker_and_is_kept() {
        let dir = crate::test_dir::TestDir::new("laravel-no-compose");
        let php = Laravel::new(Groups::default()).php;
        let entry = querion_laravel::server_entry();
        assert_eq!(php.options(&entry, dir.path()), None);
        assert!(matches!(php.found().get(dir.path()), Some(Found::None)));
        assert_eq!(php.dir(dir.path()), None);
        php.forget(dir.path());
        assert!(php.found().get(dir.path()).is_none());
    }

    #[test]
    fn the_routes_command_asks_the_binary_only_with_the_experiment_on() {
        let mut editor = Editor::with_builtin_commands();
        assert_eq!(register(&mut editor), Ok(()));
        editor.take_requests();
        let now = std::time::Instant::now();
        assert!(
            editor
                .run(ROUTES, querion_editor::Invocation::new(now))
                .is_err()
        );
        assert_eq!(editor.take_requests(), Vec::new());
        editor.set_experiments(experiments(true));
        let document = editor.focused_view().document();
        assert_eq!(
            editor.run(ROUTES, querion_editor::Invocation::new(now)),
            Ok(())
        );
        assert_eq!(
            editor.take_requests(),
            [Request::Run {
                command: ROUTES,
                document
            }]
        );
    }
}
