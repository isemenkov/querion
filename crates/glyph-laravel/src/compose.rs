//! The compose service PHP runs in: picked from the model `docker
//! compose config --format json` prints, the one with the project bound
//! at its working directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The files `docker compose` reads by default, in a project's root.
pub const FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

/// The program and arguments that print the resolved compose model.
pub const CONFIG_COMMAND: [&str; 5] = ["docker", "compose", "config", "--format", "json"];

/// Service names taken first when several services have the project.
const PREFERRED: [&str; 3] = ["app", "php", "laravel"];

/// The service the project's PHP runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    /// Where the project is in the container.
    pub dir: PathBuf,
    /// The other services that had the project too, when several did.
    pub others: Vec<String>,
}

impl Service {
    /// The `phpCommand` that runs PHP in it, in the project's directory
    /// there, as `laravel-lsp` runs its scripts from the project's root.
    #[must_use]
    pub fn php_command(&self) -> Vec<String> {
        [
            "docker",
            "compose",
            "exec",
            "-T",
            "-w",
            &self.dir.to_string_lossy(),
            &self.name,
            "php",
        ]
        .map(str::to_owned)
        .to_vec()
    }
}

/// Why no service was picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoService {
    /// No service binds the project's root.
    NotMounted,
    /// The model could not be read.
    Unreadable(String),
}

#[derive(Debug, Deserialize)]
struct Model {
    #[serde(default)]
    services: BTreeMap<String, ServiceModel>,
}

#[derive(Debug, Deserialize)]
struct ServiceModel {
    #[serde(default)]
    working_dir: Option<PathBuf>,
    #[serde(default)]
    volumes: Vec<Volume>,
}

#[derive(Debug, Deserialize)]
struct Volume {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    source: Option<PathBuf>,
    target: PathBuf,
}

/// The service of `json`, the compose model, that binds `root` at its
/// working directory, or anywhere when it names none. Several: the first
/// named `app`, `php` or `laravel`, else the first by name.
///
/// # Errors
///
/// `Unreadable` for a model that is not one, `NotMounted` when no
/// service binds `root`.
pub fn pick(json: &str, root: &Path) -> Result<Service, NoService> {
    let model: Model =
        serde_json::from_str(json).map_err(|err| NoService::Unreadable(err.to_string()))?;
    let mut found: Vec<(String, PathBuf)> = model
        .services
        .into_iter()
        .filter_map(|(name, service)| {
            let dir = project_dir(&service, root)?;
            Some((name, dir))
        })
        .collect();
    let at = PREFERRED
        .iter()
        .find_map(|preferred| found.iter().position(|(name, _)| name == preferred))
        .unwrap_or(0);
    if found.is_empty() {
        return Err(NoService::NotMounted);
    }
    let (name, dir) = found.remove(at);
    Ok(Service {
        name,
        dir,
        others: found.into_iter().map(|(name, _)| name).collect(),
    })
}

/// Where `service` binds `root`: at its working directory, or at the
/// first bind of `root` when it has none.
fn project_dir(service: &ServiceModel, root: &Path) -> Option<PathBuf> {
    let mut targets = service
        .volumes
        .iter()
        .filter(|volume| volume.kind == "bind" && volume.source.as_deref() == Some(root))
        .map(|volume| &volume.target);
    match &service.working_dir {
        Some(dir) => targets.find(|target| *target == dir).cloned(),
        None => targets.next().cloned(),
    }
}

/// Whether `has` says one of the default compose files is in the root.
#[must_use]
pub fn has_compose_file(has: impl Fn(&str) -> bool) -> bool {
    FILES.iter().any(|file| has(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAIL: &str = include_str!("../tests/fixtures/compose-sail.json");
    const CUSTOM: &str = include_str!("../tests/fixtures/compose-custom.json");

    fn root() -> &'static Path {
        Path::new("/home/me/work/shop")
    }

    #[test]
    fn a_service_without_a_working_dir_takes_its_bind_of_the_root() {
        assert_eq!(
            pick(SAIL, root()),
            Ok(Service {
                name: "laravel.test".to_owned(),
                dir: PathBuf::from("/var/www/html"),
                others: Vec::new(),
            })
        );
    }

    #[test]
    fn named_volumes_and_other_sources_are_not_the_project() {
        let picked = pick(CUSTOM, root());
        assert_eq!(
            picked.as_ref().map(|service| service.name.as_str()),
            Ok("shop-app")
        );
        assert_eq!(
            picked.map(|service| service.dir),
            Ok(PathBuf::from("/var/www/html"))
        );
    }

    #[test]
    fn a_working_dir_needs_the_root_bound_there() {
        let json = r#"{"services": {
            "app": {"working_dir": "/srv", "volumes": [{"type": "bind", "source": "/home/me/work/shop", "target": "/var/www/html"}]},
            "web": {"working_dir": "/var/www/html", "volumes": [{"type": "bind", "source": "/home/me/work/shop", "target": "/var/www/html"}]}
        }}"#;
        assert_eq!(
            pick(json, root()).map(|service| service.name),
            Ok("web".to_owned())
        );
    }

    #[test]
    fn of_several_services_a_preferred_name_wins_then_name_order() {
        let bound =
            r#"{"volumes": [{"type": "bind", "source": "/home/me/work/shop", "target": "/app"}]}"#;
        let json =
            format!(r#"{{"services": {{"worker": {bound}, "php": {bound}, "queue": {bound}}}}}"#);
        assert_eq!(
            pick(&json, root()),
            Ok(Service {
                name: "php".to_owned(),
                dir: PathBuf::from("/app"),
                others: vec!["queue".to_owned(), "worker".to_owned()],
            })
        );
        let json = format!(r#"{{"services": {{"worker": {bound}, "queue": {bound}}}}}"#);
        assert_eq!(
            pick(&json, root()).map(|service| service.name),
            Ok("queue".to_owned())
        );
    }

    #[test]
    fn no_service_with_the_project_or_no_model() {
        assert_eq!(
            pick(CUSTOM, Path::new("/home/me/work/other")),
            Err(NoService::NotMounted)
        );
        assert_eq!(pick(r#"{"name": "x"}"#, root()), Err(NoService::NotMounted));
        assert!(matches!(
            pick("no compose here", root()),
            Err(NoService::Unreadable(_))
        ));
    }

    #[test]
    fn php_runs_in_the_service_from_the_project_dir() {
        let service = Service {
            name: "app".to_owned(),
            dir: PathBuf::from("/var/www/html"),
            others: Vec::new(),
        };
        assert_eq!(
            service.php_command(),
            [
                "docker",
                "compose",
                "exec",
                "-T",
                "-w",
                "/var/www/html",
                "app",
                "php"
            ]
        );
    }

    #[test]
    fn any_default_compose_file_counts() {
        assert!(has_compose_file(|file| file == "docker-compose.yml"));
        assert!(has_compose_file(|file| file == "compose.yaml"));
        assert!(!has_compose_file(|file| file == "docker-compose.prod.yml"));
    }
}
