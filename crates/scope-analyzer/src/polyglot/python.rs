use super::{
    paths::{ancestors, extension, file_name, is_within, join_normalized, parent_directory},
    python_builtins::{BuiltinPrecedence, builtin_precedence},
    python_exports::{PackageAttribute, PackageExports, WildcardExports},
    python_imports::{ImportRequest, import_requests},
    python_lexer::{FORMATTED_NESTING_EXCEEDED, tokenize_checked},
    python_roots::{PythonProject, python_projects},
    types::{AdapterInputFile, AdapterResult, EdgeKind, EdgePrecision, MAX_SOURCE_BYTES, NodeKind},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

enum Resolution {
    Module(Module),
    External(String),
    Ambiguous(Vec<String>),
    PackageScriptSibling(String),
    AttributeOrSubmodule { package: Module, submodule: String },
    ScriptDirectoryConflict { script: String, root: String },
    InterpreterDependentBuiltin(String),
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Module {
    target: ModuleTarget,
    initializers: Vec<String>,
    segments: usize,
}

impl Module {
    fn from_segments(mut targets: Vec<ModuleTarget>) -> Option<Self> {
        let segments = targets.len();
        let target = targets.pop()?;
        let initializers = targets
            .into_iter()
            .filter_map(|parent| match parent {
                ModuleTarget::File(path) => Some(path),
                ModuleTarget::Namespace(_) => None,
            })
            .collect();
        Some(Self {
            target,
            initializers,
            segments,
        })
    }

    fn parent_package(&self, initializer: String) -> Self {
        Self {
            initializers: self
                .initializers
                .iter()
                .filter(|path| **path != initializer)
                .cloned()
                .collect(),
            target: ModuleTarget::File(initializer),
            segments: self.segments.saturating_sub(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ModuleTarget {
    File(String),
    Namespace(String),
}

impl ModuleTarget {
    fn node(&self) -> (NodeKind, String) {
        match self {
            Self::File(path) => (NodeKind::File, path.clone()),
            Self::Namespace(path) => (NodeKind::Package, format!("py:{path}")),
        }
    }

    fn path(&self) -> &str {
        match self {
            Self::File(path) | Self::Namespace(path) => path,
        }
    }

    fn package_directory(&self) -> &str {
        match self {
            Self::File(path) if file_name(path).starts_with("__init__.") => {
                parent_directory(parent_directory(path))
            }
            Self::File(path) | Self::Namespace(path) => parent_directory(path),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnclosingPackages {
    ThroughNamespaces,
    Contiguous,
}

impl EnclosingPackages {
    fn executed_by(path: &str) -> Option<Self> {
        let name = file_name(path);
        let stem = name.strip_suffix(".py")?;
        if name == "__main__.py" {
            Some(Self::ThroughNamespaces)
        } else if stem.starts_with("test_") || stem.ends_with("_test") || stem == "conftest" {
            Some(Self::Contiguous)
        } else {
            None
        }
    }
}

struct PythonIndex<'a> {
    tracked_paths: &'a BTreeSet<String>,
    package_directories: BTreeSet<String>,
    projects: Vec<PythonProject>,
    roots_by_top_level: HashMap<&'a str, BTreeSet<&'a str>>,
    exports: BTreeMap<String, PackageExports>,
}

pub(crate) fn analyze_python(
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
    edge_budget: usize,
) -> AdapterResult {
    let package_directories = tracked_paths
        .iter()
        .filter(|path| is_python_source(path))
        .flat_map(|path| ancestors(path))
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();
    let projects = python_projects(files, &package_directories);
    let index = PythonIndex {
        tracked_paths,
        roots_by_top_level: roots_by_top_level(tracked_paths, &projects),
        exports: package_exports(files, &projects),
        projects,
        package_directories,
    };
    let mut result = AdapterResult::with_edge_budget(edge_budget);
    for file in files.iter().filter(|file| is_python_source(&file.path)) {
        if result.edge_budget_exhausted() {
            break;
        }
        let Some(content) = result.source(file, MAX_SOURCE_BYTES) else {
            continue;
        };
        if let Some(packages) = EnclosingPackages::executed_by(&file.path) {
            index.link_enclosing_initializers(&mut result, &file.path, packages);
        }
        let tokens = match tokenize_checked(content) {
            Ok(tokens) => tokens,
            Err(tokens) => {
                result.gap(&file.path, FORMATTED_NESTING_EXCEEDED);
                tokens
            }
        };
        for request in import_requests(&tokens) {
            if result.edge_budget_exhausted() {
                break;
            }
            match request {
                Ok(request) => index.link(&mut result, &file.path, &request),
                Err(reason) => result.gap(&file.path, reason),
            }
        }
    }
    result
}

pub(crate) fn is_python_input(path: &str) -> bool {
    is_python_source(path) || matches!(file_name(path), "pyproject.toml" | "setup.cfg")
}

fn is_python_source(path: &str) -> bool {
    matches!(extension(path).as_str(), "py" | "pyi")
}

impl PythonIndex<'_> {
    fn link(&self, result: &mut AdapterResult, source: &str, request: &ImportRequest) {
        let module = match self.resolve(source, request) {
            Resolution::Module(module) => module,
            Resolution::AttributeOrSubmodule { package, submodule } => {
                link_module(result, source, &package);
                result.gap(
                    source,
                    format!(
                        "Python import {} binds either an attribute of {} or submodule {submodule}, and that initializer is not statically analyzable",
                        request.describe(),
                        package.target.path()
                    ),
                );
                return;
            }
            Resolution::External(name) => {
                result.node(NodeKind::External, &name);
                result.edge(
                    (NodeKind::File, source),
                    (NodeKind::External, &name),
                    EdgeKind::Import,
                    EdgePrecision::Confirmed,
                );
                return;
            }
            Resolution::Ambiguous(candidates) => {
                result.gap(
                    source,
                    format!(
                        "ambiguous Python import: {} matches {}",
                        request.describe(),
                        candidates.join(", ")
                    ),
                );
                return;
            }
            Resolution::PackageScriptSibling(target) => {
                result.gap(
                    source,
                    format!(
                        "Python import {} resolves to {target} only when {source} runs directly as a script",
                        request.describe()
                    ),
                );
                return;
            }
            Resolution::ScriptDirectoryConflict { script, root } => {
                result.gap(
                    source,
                    format!(
                        "Python import {} resolves to {script} when {source} runs directly as a script and to {root} otherwise",
                        request.describe()
                    ),
                );
                return;
            }
            Resolution::InterpreterDependentBuiltin(module) => {
                result.gap(
                    source,
                    format!(
                        "Python import {} names {module}, which is a built-in or frozen module only on some interpreters, so whether a tracked file shadows it depends on the target interpreter",
                        request.describe()
                    ),
                );
                return;
            }
            Resolution::Unresolved => {
                result.gap(
                    source,
                    format!("unresolved relative import: {}", request.describe()),
                );
                return;
            }
        };
        link_module(result, source, &module);
        if request.wildcard {
            self.link_wildcard_exports(result, source, request, &module.target);
        }
    }

    fn link_wildcard_exports(
        &self,
        result: &mut AdapterResult,
        source: &str,
        request: &ImportRequest,
        target: &ModuleTarget,
    ) {
        let ModuleTarget::File(initializer) = target else {
            return;
        };
        if !file_name(initializer).starts_with("__init__.") {
            return;
        }
        let names = match self.exports.get(initializer).map(PackageExports::wildcard) {
            Some(WildcardExports::Absent) => return,
            Some(WildcardExports::Listed(names)) => names,
            Some(WildcardExports::Dynamic) | None => {
                if self.has_submodules(parent_directory(initializer)) {
                    result.gap(
                        source,
                        format!(
                            "Python import {} loads the submodules {initializer} lists in __all__, and that list is not statically analyzable",
                            request.describe()
                        ),
                    );
                }
                return;
            }
        };
        for name in names {
            let member = ImportRequest {
                level: request.level,
                module: request.module.clone(),
                member: Some(name.clone()),
                wildcard: false,
            };
            self.link(result, source, &member);
        }
    }

    fn has_submodules(&self, package: &str) -> bool {
        let prefix = format!("{package}/");
        self.tracked_paths
            .range(prefix.clone()..)
            .take_while(|path| path.starts_with(&prefix))
            .any(|path| {
                is_python_source(path)
                    && !(parent_directory(path) == package
                        && file_name(path).starts_with("__init__."))
            })
    }

    fn link_enclosing_initializers(
        &self,
        result: &mut AdapterResult,
        source: &str,
        packages: EnclosingPackages,
    ) {
        let directory = parent_directory(source);
        let roots = self.import_roots(source);
        let mut package = directory;
        while !package.is_empty() && !roots.contains(&package) {
            let Some(initializer) = self.initializer(package) else {
                if packages == EnclosingPackages::Contiguous {
                    break;
                }
                package = parent_directory(package);
                continue;
            };
            result.node(NodeKind::File, &initializer);
            result.edge(
                (NodeKind::File, source),
                (NodeKind::File, &initializer),
                EdgeKind::Import,
                EdgePrecision::Confirmed,
            );
            package = parent_directory(package);
        }
    }

    fn initializer(&self, package: &str) -> Option<String> {
        ["__init__.py", "__init__.pyi"]
            .into_iter()
            .filter_map(|init| join_normalized(package, init))
            .find(|candidate| self.tracked_paths.contains(candidate))
    }

    fn import_roots(&self, source: &str) -> Vec<&str> {
        let directory = parent_directory(source);
        self.projects
            .iter()
            .find(|project| is_within(&project.directory, directory))
            .map(|project| project.import_roots(source))
            .unwrap_or_default()
    }

    fn resolve(&self, source: &str, request: &ImportRequest) -> Resolution {
        let resolution = self.resolve_import(source, request);
        let (Resolution::Module(module), Some(member)) = (&resolution, &request.member) else {
            return resolution;
        };
        let qualified = request
            .module
            .split('.')
            .filter(|segment| !segment.is_empty());
        if module.segments != qualified.count() + 1 {
            return resolution;
        }
        let Some(initializer) = self.initializer(module.target.package_directory()) else {
            return resolution;
        };
        let attribute = self
            .exports
            .get(&initializer)
            .map(|exports| exports.attribute(member));
        match attribute {
            Some(PackageAttribute::Absent) => resolution,
            Some(PackageAttribute::Defined) => {
                Resolution::Module(module.parent_package(initializer))
            }
            Some(PackageAttribute::Dynamic) | None => Resolution::AttributeOrSubmodule {
                package: module.parent_package(initializer),
                submodule: module.target.path().to_owned(),
            },
        }
    }

    fn resolve_import(&self, source: &str, request: &ImportRequest) -> Resolution {
        let directory = parent_directory(source);
        let qualified = request
            .member
            .as_ref()
            .map(|member| dotted_join(&request.module, member));
        if request.level == 0 {
            let top_level = request.module.split('.').next().unwrap_or_default();
            let builtin = builtin_precedence(top_level);
            if builtin == Some(BuiltinPrecedence::Always) {
                return Resolution::External(top_level.to_owned());
            }
            return match self
                .resolve_absolute(source, qualified.as_deref().unwrap_or(&request.module))
            {
                Some(_) if builtin.is_some() => {
                    Resolution::InterpreterDependentBuiltin(top_level.to_owned())
                }
                Some(resolution) => resolution,
                None => Resolution::External(top_level.to_owned()),
            };
        }
        let Some(base) = relative_base(directory, request.level) else {
            return Resolution::Unresolved;
        };
        qualified
            .iter()
            .map(String::as_str)
            .chain([request.module.as_str()])
            .find_map(|module| self.resolve_module(base, module))
            .map_or(Resolution::Unresolved, Resolution::Module)
    }

    fn resolve_absolute(&self, source: &str, dotted: &str) -> Option<Resolution> {
        let directory = parent_directory(source);
        let owner = self
            .projects
            .iter()
            .position(|project| is_within(&project.directory, directory));
        let mut local = self.import_roots(source);
        local.push("");
        if let Some(module) = self.search(&local, dotted) {
            return Some(self.against_script_directory(&local, directory, dotted, module));
        }
        if let Some(sibling) = self.script_sibling(directory, dotted) {
            return Some(sibling);
        }
        let top_level = dotted.split('.').next()?;
        let providers = self.roots_by_top_level.get(top_level)?;
        let mut foreign = self
            .projects
            .iter()
            .enumerate()
            .filter(|(index, _)| Some(*index) != owner)
            .filter(|(_, project)| {
                let mut roots = project.roots.iter().map(String::as_str);
                roots.any(|root| providers.contains(root))
            })
            .filter_map(|(_, project)| {
                let roots = project.roots.iter().map(String::as_str).collect::<Vec<_>>();
                self.search(&roots, dotted)
            })
            .collect::<Vec<_>>();
        foreign.sort_by(|left, right| left.target.path().cmp(right.target.path()));
        foreign.dedup_by(|next, kept| next.target == kept.target);
        match foreign.len() {
            0 => None,
            1 => foreign.pop().map(Resolution::Module),
            _ => Some(Resolution::Ambiguous(
                foreign
                    .iter()
                    .map(|module| module.target.path().to_owned())
                    .collect(),
            )),
        }
    }

    fn against_script_directory(
        &self,
        roots: &[&str],
        directory: &str,
        dotted: &str,
        module: Module,
    ) -> Resolution {
        let script_directory = !directory.is_empty()
            && !roots.contains(&directory)
            && self.initializer(directory).is_none();
        match script_directory
            .then(|| self.search(&[directory], dotted))
            .flatten()
        {
            Some(sibling)
                if sibling.target != module.target
                    && matches!(sibling.target, ModuleTarget::File(_)) =>
            {
                Resolution::ScriptDirectoryConflict {
                    script: sibling.target.path().to_owned(),
                    root: module.target.path().to_owned(),
                }
            }
            Some(_) | None => Resolution::Module(module),
        }
    }

    fn script_sibling(&self, directory: &str, dotted: &str) -> Option<Resolution> {
        if directory.is_empty() {
            return None;
        }
        let module = self.search(&[directory], dotted)?;
        Some(if self.initializer(directory).is_some() {
            Resolution::PackageScriptSibling(module.target.path().to_owned())
        } else {
            Resolution::Module(module)
        })
    }

    fn search(&self, roots: &[&str], dotted: &str) -> Option<Module> {
        Module::from_segments(self.resolve_segments(roots, dotted))
    }

    fn resolve_module(&self, base: &str, dotted: &str) -> Option<Module> {
        if dotted.is_empty() {
            let target = self.initializer(base).map(ModuleTarget::File).or_else(|| {
                self.package_directories
                    .contains(base)
                    .then(|| ModuleTarget::Namespace(base.to_owned()))
            })?;
            return Some(Module {
                target,
                initializers: Vec::new(),
                segments: 0,
            });
        }
        let targets = self.resolve_segments(&[base], dotted);
        (targets.len() == dotted.split('.').count())
            .then(|| Module::from_segments(targets))
            .flatten()
    }

    fn resolve_segments(&self, roots: &[&str], dotted: &str) -> Vec<ModuleTarget> {
        let mut directories = roots
            .iter()
            .map(|root| (*root).to_owned())
            .collect::<Vec<_>>();
        let mut targets = Vec::new();
        for segment in dotted.split('.') {
            let Some((target, children)) = self.resolve_segment(&directories, segment) else {
                break;
            };
            targets.push(target);
            directories = children;
        }
        targets
    }

    fn resolve_segment(
        &self,
        directories: &[String],
        segment: &str,
    ) -> Option<(ModuleTarget, Vec<String>)> {
        let mut portions = Vec::new();
        for path in directories
            .iter()
            .filter_map(|directory| join_normalized(directory, segment))
        {
            if let Some(initializer) = self.initializer(&path) {
                return Some((ModuleTarget::File(initializer), vec![path]));
            }
            if let Some(module) = [".py", ".pyi"]
                .map(|suffix| format!("{path}{suffix}"))
                .into_iter()
                .find(|candidate| self.tracked_paths.contains(candidate))
            {
                return Some((ModuleTarget::File(module), Vec::new()));
            }
            if self.package_directories.contains(&path) {
                portions.push(path);
            }
        }
        let first = portions.first()?.clone();
        Some((ModuleTarget::Namespace(first), portions))
    }
}

fn link_module(result: &mut AdapterResult, source: &str, module: &Module) {
    let initializers = module
        .initializers
        .iter()
        .map(|path| (NodeKind::File, path.clone()));
    for (kind, key) in initializers.chain([module.target.node()]) {
        if kind == NodeKind::File && key == source {
            continue;
        }
        result.node(kind, &key);
        result.edge(
            (NodeKind::File, source),
            (kind, &key),
            EdgeKind::Import,
            EdgePrecision::Confirmed,
        );
    }
}

fn roots_by_top_level<'a>(
    tracked_paths: &'a BTreeSet<String>,
    projects: &[PythonProject],
) -> HashMap<&'a str, BTreeSet<&'a str>> {
    let roots = projects
        .iter()
        .flat_map(|project| &project.roots)
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let mut roots_by_top_level = HashMap::<_, BTreeSet<_>>::new();
    for path in tracked_paths.iter().filter(|path| is_python_source(path)) {
        let module = path.rsplit_once('.').map(|(module, _)| module);
        for provider in module.into_iter().chain(ancestors(path)) {
            let root = parent_directory(provider);
            if roots.contains(root) {
                roots_by_top_level
                    .entry(file_name(provider))
                    .or_default()
                    .insert(root);
            }
        }
    }
    roots_by_top_level
}

fn package_exports(
    files: &[AdapterInputFile],
    projects: &[PythonProject],
) -> BTreeMap<String, PackageExports> {
    files
        .iter()
        .filter(|file| matches!(file_name(&file.path), "__init__.py" | "__init__.pyi"))
        .filter_map(|file| {
            let content = file.content.as_deref()?;
            let packages = package_names(projects, parent_directory(&file.path));
            (content.len() <= MAX_SOURCE_BYTES)
                .then(|| (file.path.clone(), PackageExports::scan(&packages, content)))
        })
        .collect()
}

fn package_names(projects: &[PythonProject], directory: &str) -> Vec<String> {
    let mut names = projects
        .iter()
        .flat_map(|project| project.roots.iter().chain(&project.pytest_roots))
        .map(String::as_str)
        .chain([""])
        .filter(|root| is_within(root, directory) && *root != directory)
        .map(|root| {
            directory
                .strip_prefix(root)
                .unwrap_or(directory)
                .trim_start_matches('/')
                .replace('/', ".")
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

fn dotted_join(module: &str, member: &str) -> String {
    if module.is_empty() {
        member.to_owned()
    } else {
        format!("{module}.{member}")
    }
}

fn relative_base(directory: &str, level: usize) -> Option<&str> {
    let mut base = directory;
    for _ in 1..level {
        if base.is_empty() {
            return None;
        }
        base = parent_directory(base);
    }
    Some(base)
}
