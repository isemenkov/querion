//! The desktop keyring (Secret Service over D-Bus), on a thread of its
//! own: a call waits while the desktop asks to unlock it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use querion_db_protocol::{KeyringDocker, KeyringItem};
use secret_service::blocking::{Item, SecretService};
use secret_service::{EncryptionType, Error};
use zeroize::Zeroizing;

use super::Password;

const APPLICATION: &str = "querion";
const CONTENT_TYPE: &str = "text/plain";

/// Why the keyring did not do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// No keyring answers.
    NoService,
    /// The user closed the desktop's prompt.
    Dismissed,
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoService => f.write_str("no keyring is running"),
            Self::Dismissed => f.write_str("the keyring stayed locked"),
            Self::Other(why) => write!(f, "the keyring failed: {why}"),
        }
    }
}

pub(crate) trait Service: Send {
    fn find(&self, item: &KeyringItem) -> Result<Option<Password>, Failure>;
    fn keep(&self, item: &KeyringItem, password: &Password) -> Result<(), Failure>;
    /// Whether a password is kept for the item's account; nothing is
    /// unlocked for it.
    fn has(&self, item: &KeyringItem) -> Result<bool, Failure>;
    fn list(&self) -> Result<Vec<KeyringItem>, Failure>;
    fn forget(&self, item: &KeyringItem) -> Result<(), Failure>;
}

type Job = Box<dyn FnOnce(&dyn Service) + Send>;

struct Inner {
    /// The service, until its thread starts with it.
    service: Option<Box<dyn Service>>,
    jobs: Option<Sender<Job>>,
}

/// Sends jobs to the keyring's thread, started by the first one.
#[derive(Clone)]
pub(crate) struct Keyring {
    inner: Arc<Mutex<Inner>>,
    told: Arc<AtomicBool>,
}

impl Keyring {
    pub(crate) fn new(service: impl Service + 'static) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                service: Some(Box::new(service)),
                jobs: None,
            })),
            told: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Runs `job` after the ones before it.
    pub(crate) fn run(&self, job: impl FnOnce(&dyn Service) + Send + 'static) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(service) = inner.service.take() {
            let (jobs, received) = channel::<Job>();
            let started = thread::Builder::new()
                .name("keyring".to_owned())
                .spawn(move || serve(&*service, received));
            if let Err(err) = started {
                eprintln!("cannot start the keyring thread: {err}");
            }
            inner.jobs = Some(jobs);
        }
        let job: Job = Box::new(job);
        if let Some(jobs) = &inner.jobs
            && let Err(refused) = jobs.send(job)
        {
            // Its thread never started.
            (refused.0)(&NoThread);
        }
    }

    /// What to say of the failure: that no keyring runs once only.
    pub(crate) fn say(&self, failure: &Failure) -> Option<String> {
        match failure {
            Failure::Dismissed => None,
            Failure::NoService if self.told.swap(true, Ordering::AcqRel) => None,
            failure => Some(failure.to_string()),
        }
    }
}

fn serve(service: &dyn Service, jobs: Receiver<Job>) {
    for job in jobs {
        job(service);
    }
}

struct NoThread;

impl NoThread {
    fn failure() -> Failure {
        Failure::Other("no thread for it".to_owned())
    }
}

impl Service for NoThread {
    fn find(&self, _: &KeyringItem) -> Result<Option<Password>, Failure> {
        Err(Self::failure())
    }

    fn keep(&self, _: &KeyringItem, _: &Password) -> Result<(), Failure> {
        Err(Self::failure())
    }

    fn has(&self, _: &KeyringItem) -> Result<bool, Failure> {
        Err(Self::failure())
    }

    fn list(&self) -> Result<Vec<KeyringItem>, Failure> {
        Err(Self::failure())
    }

    fn forget(&self, _: &KeyringItem) -> Result<(), Failure> {
        Err(Self::failure())
    }
}

/// The user's keyring, connected to anew by each call, so one that
/// started later or again is found.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Desktop;

impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        match err {
            Error::Prompt => Self::Dismissed,
            Error::Unavailable => Self::NoService,
            err => Self::Other(err.to_string()),
        }
    }
}

fn connect() -> Result<SecretService<'static>, Failure> {
    // Neither a bus without the service nor a dead bus is `Unavailable`.
    SecretService::connect(EncryptionType::Dh).map_err(|_| Failure::NoService)
}

/// The docker attributes only for a container's item, so the items kept
/// before they were added are found as they are.
fn attributes(item: &KeyringItem) -> HashMap<&str, &str> {
    let mut attributes = HashMap::from([
        ("application", APPLICATION),
        ("engine", item.engine.as_str()),
        ("host", item.host.as_str()),
        ("port", item.port.as_str()),
        ("user", item.user.as_str()),
        ("ssh", item.ssh.as_str()),
    ]);
    if let Some(docker) = &item.docker {
        attributes.insert("docker", docker.container.as_str());
        attributes.insert("docker-context", docker.context.as_str());
    }
    attributes
}

/// Every item for `item`, the unlocked ones first.
fn found<'a>(
    service: &'a SecretService<'a>,
    attributes: HashMap<&str, &str>,
) -> Result<Vec<Item<'a>>, Failure> {
    let found = service.search_items(attributes)?;
    Ok(found.unlocked.into_iter().chain(found.locked).collect())
}

fn unlock(item: &Item<'_>) -> Result<(), Failure> {
    if item.is_locked()? {
        item.unlock()?;
    }
    Ok(())
}

impl Service for Desktop {
    fn find(&self, item: &KeyringItem) -> Result<Option<Password>, Failure> {
        let service = connect()?;
        let items = found(&service, attributes(item))?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        unlock(item)?;
        let secret = Zeroizing::new(item.get_secret()?);
        Ok(Some(Password::from(secret)))
    }

    fn keep(&self, item: &KeyringItem, password: &Password) -> Result<(), Failure> {
        let service = connect()?;
        // The one `find` gives is the one to change.
        if let Some(kept) = found(&service, attributes(item))?.first() {
            unlock(kept)?;
            kept.set_secret(password.bytes(), CONTENT_TYPE)?;
            kept.set_label(&item.label)?;
            return Ok(());
        }
        let collection = service.get_default_collection()?;
        if collection.is_locked()? {
            collection.unlock()?;
        }
        collection.create_item(
            &item.label,
            attributes(item),
            password.bytes(),
            true,
            CONTENT_TYPE,
        )?;
        Ok(())
    }

    fn has(&self, item: &KeyringItem) -> Result<bool, Failure> {
        let service = connect()?;
        Ok(!found(&service, attributes(item))?.is_empty())
    }

    fn list(&self) -> Result<Vec<KeyringItem>, Failure> {
        let service = connect()?;
        let mut items = Vec::new();
        for item in found(&service, HashMap::from([("application", APPLICATION)]))? {
            let mut attributes = item.get_attributes()?;
            let mut take = |name: &str| attributes.remove(name);
            // An item of another Querion feature or of another program.
            let (Some(engine), Some(host), Some(port), Some(user), Some(ssh)) = (
                take("engine"),
                take("host"),
                take("port"),
                take("user"),
                take("ssh"),
            ) else {
                continue;
            };
            items.push(KeyringItem {
                label: item.get_label()?,
                engine,
                host,
                port,
                user,
                ssh,
                docker: take("docker").map(|container| {
                    Box::new(KeyringDocker {
                        container,
                        context: take("docker-context").unwrap_or_default(),
                    })
                }),
            });
        }
        items.sort();
        Ok(items)
    }

    fn forget(&self, item: &KeyringItem) -> Result<(), Failure> {
        let service = connect()?;
        for item in found(&service, attributes(item))? {
            unlock(&item)?;
            item.delete()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(docker: Option<KeyringDocker>) -> KeyringItem {
        KeyringItem {
            label: "Querion: shop".to_owned(),
            engine: "postgres".to_owned(),
            host: String::new(),
            port: "5432".to_owned(),
            user: "shop".to_owned(),
            ssh: String::new(),
            docker: docker.map(Box::new),
        }
    }

    #[test]
    fn a_container_s_item_is_found_by_its_container_and_context() {
        let of_docker = item(Some(KeyringDocker {
            container: "shop/db".to_owned(),
            context: "prod".to_owned(),
        }));
        let docker = attributes(&of_docker);
        assert_eq!(docker.get("docker"), Some(&"shop/db"));
        assert_eq!(docker.get("docker-context"), Some(&"prod"));
        assert_eq!(docker.get("host"), Some(&""));
        let of_server = item(None);
        let plain = attributes(&of_server);
        assert_eq!(plain.get("docker"), None);
        assert_eq!(plain.get("docker-context"), None);
        assert_eq!(plain.len() + 2, docker.len());
    }
}
