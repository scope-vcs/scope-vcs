use super::reachability::{DependencyRoot, DependencyRootKind};
use crate::repo_config::RepoConfig;

const ROUTE_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx"];
const TEST_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
const VITE_CONFIG_EXTENSIONS: &[&str] = &["ts", "js", "mjs"];
const APP_ROUTER_FILES: &[&str] = &["page", "layout", "route", "loading", "error"];
const WORKFLOW_DIRECTORY: &str = ".github/workflows/";
const MAKEFILE_NAMES: &[&str] = &["Makefile", "makefile", "GNUmakefile"];

struct PathParts<'a> {
    directories: Vec<&'a str>,
    name: &'a str,
    stem: &'a str,
    extension: &'a str,
}

impl<'a> PathParts<'a> {
    fn new(path: &'a str) -> Self {
        let mut segments = path.split('/').collect::<Vec<_>>();
        let name = segments.pop().unwrap_or(path);
        let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        Self {
            directories: segments,
            name,
            stem,
            extension,
        }
    }

    fn has_extension(&self, extensions: &[&str]) -> bool {
        extensions.contains(&self.extension)
    }

    fn has_directory(&self, name: &str) -> bool {
        self.directories.contains(&name)
    }

    fn has_directory_pair(&self, parent: &str, child: &str) -> bool {
        self.directories
            .windows(2)
            .any(|pair| pair[0] == parent && pair[1] == child)
    }

    fn parent_is(&self, name: &str) -> bool {
        self.directories.last() == Some(&name)
    }

    fn is_go_ignored(&self) -> bool {
        self.directories.iter().chain([&self.name]).any(|segment| {
            *segment == "testdata" || segment.starts_with('.') || segment.starts_with('_')
        })
    }

    fn is_test_named(&self) -> bool {
        let inner = self.stem.rsplit_once('.').map(|(_, marker)| marker);
        matches!(inner, Some("test" | "spec"))
    }
}

pub fn is_workflow_root_file(path: &str) -> bool {
    path.strip_prefix(WORKFLOW_DIRECTORY).is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

pub fn convention_roots(paths: &[String]) -> Vec<DependencyRoot> {
    sorted_roots(paths.iter().filter_map(|path| convention_root(path)))
}

pub fn configured_roots(paths: &[String], config: &RepoConfig) -> Vec<DependencyRoot> {
    sorted_roots(paths.iter().filter_map(|path| {
        config.configured_root_pattern(path).map(|pattern| {
            DependencyRoot::new(
                path.as_str(),
                DependencyRootKind::Configured,
                format!("repo config dependencies.roots {pattern}"),
            )
        })
    }))
}

pub fn discover_roots_from_paths(paths: &[String], config: &RepoConfig) -> Vec<DependencyRoot> {
    sorted_roots(
        convention_roots(paths)
            .into_iter()
            .chain(configured_roots(paths, config)),
    )
}

pub fn sorted_roots(roots: impl IntoIterator<Item = DependencyRoot>) -> Vec<DependencyRoot> {
    let mut roots = roots.into_iter().collect::<Vec<_>>();
    roots.sort();
    roots.dedup();
    roots
}

fn convention_root(path: &str) -> Option<DependencyRoot> {
    let parts = PathParts::new(path);
    let (kind, source) = if is_test(&parts) {
        (DependencyRootKind::Test, "test file convention")
    } else if let Some(source) = polyglot_test_source(&parts) {
        (DependencyRootKind::Test, source)
    } else if let Some(convention) = build_entry(path, &parts) {
        convention
    } else {
        (
            DependencyRootKind::FrameworkRoute,
            framework_source(&parts)?,
        )
    };
    Some(DependencyRoot::new(path, kind, source))
}

fn is_test(parts: &PathParts<'_>) -> bool {
    (parts.is_test_named() && parts.has_extension(TEST_EXTENSIONS))
        || (parts.has_directory("__tests__") && parts.has_extension(TEST_EXTENSIONS))
}

fn polyglot_test_source(parts: &PathParts<'_>) -> Option<&'static str> {
    match parts.extension {
        "go" if parts.stem.ends_with("_test") && !parts.is_go_ignored() => {
            Some("go test file convention")
        }
        "py" if parts.stem.starts_with("test_")
            || parts.stem.ends_with("_test")
            || parts.stem == "conftest" =>
        {
            Some("python test file convention")
        }
        _ => None,
    }
}

fn build_entry(path: &str, parts: &PathParts<'_>) -> Option<(DependencyRootKind, &'static str)> {
    if parts.name.starts_with("Dockerfile")
        || parts.name.starts_with("Containerfile")
        || parts.extension == "dockerfile"
    {
        return Some((
            DependencyRootKind::PackageEntry,
            "container build file convention",
        ));
    }
    if MAKEFILE_NAMES.contains(&parts.name) || parts.extension == "mk" {
        return Some((DependencyRootKind::Script, "makefile convention"));
    }
    if is_workflow_root_file(path) {
        return Some((DependencyRootKind::Workflow, "workflow file convention"));
    }
    if parts.name == "__main__.py" {
        return Some((
            DependencyRootKind::PackageEntry,
            "python __main__ convention",
        ));
    }
    None
}

fn framework_source(parts: &PathParts<'_>) -> Option<&'static str> {
    if parts.name.ends_with(".d.ts") {
        return None;
    }
    if parts.has_extension(ROUTE_EXTENSIONS) {
        if parts.has_directory_pair("src", "routes") {
            return Some("src/routes convention");
        }
        if parts.has_directory("app") && APP_ROUTER_FILES.contains(&parts.stem) {
            return Some("app router convention");
        }
        if parts.has_directory("pages") {
            return Some("pages router convention");
        }
        if parts.parent_is("src") && (parts.stem == "main" || parts.stem.starts_with("entry-")) {
            return Some("src entry convention");
        }
    }
    if parts.stem == "vite.config" && parts.has_extension(VITE_CONFIG_EXTENSIONS) {
        return Some("vite config convention");
    }
    if parts.stem.starts_with("tsconfig") && parts.extension == "json" {
        return Some("tsconfig convention");
    }
    None
}
