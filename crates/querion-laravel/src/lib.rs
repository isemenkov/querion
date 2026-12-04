//! The Laravel experiment: Laravel's language server as an extra server
//! of PHP documents in projects with `artisan`, PHP run in the project's
//! compose service, and the rows of the routes picker. Nothing here runs
//! a process or touches the file system; the binary does.

pub mod compose;
pub mod routes;

use std::path::Path;

use querion_config::{LanguageServer, Languages};

/// The experiment's name in `[experimental]`.
pub const EXPERIMENT: &str = "laravel";
/// The program of Laravel's language server.
pub const COMMAND: &str = "laravel-lsp";
/// The language whose documents get the server.
pub const LANGUAGE: &str = "php";
/// The file that marks a Laravel project's root.
pub const MARKER: &str = "artisan";
/// The server's request for one of its indexes by `name`.
pub const DATA_METHOD: &str = "laravel/data";

/// The entry the experiment adds: `laravel-lsp` from `PATH`, only in a
/// root holding `artisan`.
#[must_use]
pub fn server_entry() -> LanguageServer {
    let mut server = LanguageServer::new(COMMAND.to_owned(), Vec::new());
    server.roots = Some(vec![MARKER.to_owned()]);
    server.roots_required = true;
    server
}

/// Whether `server` runs Laravel's language server, by its program's
/// file name.
#[must_use]
pub fn is_server(server: &LanguageServer) -> bool {
    Path::new(&server.command)
        .file_name()
        .is_some_and(|name| name == COMMAND)
}

/// `languages` with the entry after the PHP language's own servers,
/// unless one of them already runs Laravel's server; unchanged without
/// a PHP language.
#[must_use]
pub fn with_server(languages: &Languages) -> Languages {
    let mut languages = languages.clone();
    if let Some(php) = languages.get_mut(LANGUAGE)
        && !php.language_servers.iter().any(is_server)
    {
        php.language_servers.push(server_entry());
    }
    languages
}

/// The params of `laravel/data` for the routes index.
#[must_use]
pub fn routes_params() -> serde_json::Value {
    serde_json::json!({ "name": "routes" })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use querion_config::Languages;

    use super::*;

    fn php_commands(languages: &Languages) -> Vec<String> {
        languages
            .iter()
            .find(|language| language.name == LANGUAGE)
            .map_or_default(|php| {
                php.language_servers
                    .iter()
                    .map(|server| server.command.clone())
                    .collect()
            })
    }

    #[test]
    fn the_entry_comes_after_the_php_servers_once() {
        let builtin = Languages::builtin();
        let mut expected = php_commands(&builtin);
        expected.push(COMMAND.to_owned());
        let once = with_server(&builtin);
        assert_eq!(php_commands(&once), expected);
        assert_eq!(with_server(&once), once);
        let added = once
            .iter()
            .find(|language| language.name == LANGUAGE)
            .and_then(|php| php.language_servers.last());
        assert_eq!(added, Some(&server_entry()));
        assert!(added.is_some_and(|server| server.roots_required));
    }

    #[test]
    fn a_user_entry_of_the_server_is_kept_as_it_is() {
        let user = Languages::parse(
            "[[language]]\nname = \"php\"\ngrammar = \"php\"\nfile-types = [\"php\"]\n[[language.language-server]]\ncommand = \"intelephense\"\n[[language.language-server]]\ncommand = \"/opt/bin/laravel-lsp\"\n[language.language-server.initialization-options]\nphpEnvironment = \"herd\"\n",
            Path::new("languages.toml"),
            &["php"],
        )
        .unwrap_or_else(|errors| panic!("{errors:?}"));
        assert_eq!(with_server(&user), user);
    }

    #[test]
    fn languages_without_php_stay_as_they_are() {
        assert_eq!(with_server(&Languages::default()), Languages::default());
    }

    #[test]
    fn the_server_is_known_by_its_file_name() {
        let named = |command: &str| is_server(&LanguageServer::new(command.to_owned(), Vec::new()));
        assert!(named("laravel-lsp"));
        assert!(named("/home/me/.local/bin/laravel-lsp"));
        assert!(!named("intelephense"));
        assert!(!named("laravel-lsp-wrapper"));
    }
}
