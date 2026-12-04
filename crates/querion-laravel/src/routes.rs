//! The rows of the routes picker, from `laravel-lsp`'s answer to
//! `laravel/data` for `routes`: each route with where its action is.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// One route as the picker shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Its methods without `HEAD`, joined by `|`.
    pub method: String,
    pub uri: String,
    pub name: Option<String>,
    /// The controller's class name and method as `Controller@method`,
    /// `Closure`, or `None` for one without, such as a Folio page.
    pub action: Option<String>,
    /// The file of its action, or of the closure or page, absolute.
    pub path: PathBuf,
    /// Zero-based.
    pub line: usize,
}

#[derive(Debug, Deserialize)]
struct Entry {
    #[serde(default)]
    method: String,
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    line: Option<u64>,
}

/// The routes of `json`, the answer, with their files under `root`, the
/// project's root; a file named in the container's project directory
/// `container` is taken as the same file under `root`. Routes without a
/// file are left out and counted.
///
/// # Errors
///
/// What is wrong with an answer that is not a list of routes.
pub fn rows(
    json: &str,
    root: &Path,
    container: Option<&Path>,
) -> Result<(Vec<Route>, usize), String> {
    let entries: Vec<Entry> =
        serde_json::from_str(json).map_err(|err| format!("unreadable routes: {err}"))?;
    let mut left_out = 0;
    let mut routes = Vec::new();
    for entry in entries {
        let Some(path) = entry
            .filename
            .as_deref()
            .filter(|name| !name.is_empty())
            .map(|name| host_path(name, root, container))
        else {
            left_out += 1;
            continue;
        };
        routes.push(Route {
            method: entry.method,
            uri: shown_uri(&entry.uri),
            name: entry.name.filter(|name| !name.is_empty()),
            action: entry.action.as_deref().map(short_action),
            path,
            line: entry
                .line
                .and_then(|line| usize::try_from(line).ok())
                .unwrap_or(0)
                .saturating_sub(1),
        });
    }
    Ok((routes, left_out))
}

/// A URI as written in the route file, `/` for the root.
fn shown_uri(uri: &str) -> String {
    if uri.starts_with('/') {
        uri.to_owned()
    } else {
        format!("/{uri}")
    }
}

/// `App\Http\Controllers\ShopController@index` as `ShopController@index`;
/// an invokable controller by its class's name.
fn short_action(action: &str) -> String {
    let (class, method) = action
        .split_once('@')
        .map_or((action, None), |(class, method)| (class, Some(method)));
    let class = class.rsplit('\\').next().unwrap_or(class);
    match method {
        Some(method) => format!("{class}@{method}"),
        None => class.to_owned(),
    }
}

fn host_path(name: &str, root: &Path, container: Option<&Path>) -> PathBuf {
    let path = Path::new(name);
    if path.is_relative() {
        return root.join(path);
    }
    container
        .and_then(|dir| path.strip_prefix(dir).ok())
        .map_or_else(|| path.to_path_buf(), |rest| root.join(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = include_str!("../tests/fixtures/routes-v0.0.32.json");

    fn root() -> &'static Path {
        Path::new("/home/me/work/shop")
    }

    #[test]
    fn routes_come_with_their_action_file_and_line() {
        let Ok((routes, left_out)) = rows(ANSWER, root(), Some(Path::new("/var/www/html"))) else {
            panic!("not read");
        };
        assert_eq!(left_out, 1);
        assert_eq!(
            routes,
            [
                Route {
                    method: "GET".to_owned(),
                    uri: "/".to_owned(),
                    name: None,
                    action: Some("Closure".to_owned()),
                    path: root().join("routes/web.php"),
                    line: 6,
                },
                Route {
                    method: "GET".to_owned(),
                    uri: "/products/{product}".to_owned(),
                    name: Some("products.show".to_owned()),
                    action: Some("ProductController@show".to_owned()),
                    path: root().join("app/Http/Controllers/ProductController.php"),
                    line: 21,
                },
                Route {
                    method: "POST|PUT".to_owned(),
                    uri: "/checkout".to_owned(),
                    name: Some("checkout".to_owned()),
                    action: Some("CheckoutController".to_owned()),
                    path: root().join("app/Http/Controllers/CheckoutController.php"),
                    line: 9,
                },
                Route {
                    method: "GET".to_owned(),
                    uri: "/about".to_owned(),
                    name: Some("about".to_owned()),
                    action: None,
                    path: root().join("resources/views/pages/about.blade.php"),
                    line: 0,
                },
                Route {
                    method: "GET".to_owned(),
                    uri: "/health".to_owned(),
                    name: None,
                    action: Some("HealthController@__invoke".to_owned()),
                    path: root().join("app/Http/Controllers/HealthController.php"),
                    line: 11,
                },
            ]
        );
    }

    #[test]
    fn a_container_path_outside_the_project_dir_stays() {
        let json =
            r#"[{"method": "GET", "uri": "x", "filename": "/usr/share/php/a.php", "line": 2}]"#;
        let routes = rows(json, root(), Some(Path::new("/var/www/html"))).map(|(routes, _)| routes);
        assert_eq!(
            routes.map(|routes| routes
                .into_iter()
                .map(|route| route.path)
                .collect::<Vec<_>>()),
            Ok(vec![PathBuf::from("/usr/share/php/a.php")])
        );
    }

    #[test]
    fn an_answer_of_another_shape_is_an_error() {
        assert!(rows(r#"{"routes": []}"#, root(), None).is_err());
        assert!(rows("null", root(), None).is_err());
        assert_eq!(rows("[]", root(), None), Ok((Vec::new(), 0)));
    }
}
