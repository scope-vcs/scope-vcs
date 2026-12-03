use crate::{
    paths::{ancestors, extension, file_name, is_within, join, parent_directory},
    python_builtins::{BuiltinPrecedence, builtin_precedence},
    python_lexer::{Token, tokenize},
    python_roots::{PythonProject, python_projects},
    types::{
        AdapterEdgeKind, AdapterEdgePrecision, AdapterInputFile, AdapterLanguage, AdapterNodeKind,
        AdapterResult, MAX_SOURCE_BYTES,
    },
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImportRequest {
    level: usize,
    module: String,
    member: Option<String>,
}

impl ImportRequest {
    fn describe(&self) -> String {
        let dots = ".".repeat(self.level);
        match &self.member {
            Some(member) => format!("from {dots}{} import {member}", self.module),
            None => format!("{dots}{}", self.module),
        }
    }
}

enum Resolution {
    Module(Module),
    External(String),
    Ambiguous(Vec<String>),
    PackageScriptSibling(String),
    ScriptDirectoryConflict { script: String, root: String },
    InterpreterDependentBuiltin(String),
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Module {
    target: ModuleTarget,
    initializers: Vec<String>,
}

impl Module {
    fn from_segments(mut targets: Vec<ModuleTarget>) -> Option<Self> {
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
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ModuleTarget {
    File(String),
    Namespace(String),
}

impl ModuleTarget {
    fn node(&self) -> (AdapterNodeKind, String) {
        match self {
            Self::File(path) => (AdapterNodeKind::File, path.clone()),
            Self::Namespace(path) => (AdapterNodeKind::Package, format!("py:{path}")),
        }
    }

    fn path(&self) -> &str {
        match self {
            Self::File(path) | Self::Namespace(path) => path,
        }
    }
}

struct PythonIndex<'a> {
    tracked_paths: &'a BTreeSet<String>,
    package_directories: BTreeSet<String>,
    projects: Vec<PythonProject>,
}

pub fn analyze_python(
    files: &[AdapterInputFile],
    tracked_paths: &BTreeSet<String>,
) -> AdapterResult {
    let package_directories = tracked_paths
        .iter()
        .filter(|path| is_python_source(path))
        .flat_map(|path| ancestors(path))
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>();
    let index = PythonIndex {
        tracked_paths,
        projects: python_projects(files, &package_directories),
        package_directories,
    };
    let mut result = AdapterResult::default();
    for file in files.iter().filter(|file| is_python_source(&file.path)) {
        let Some(content) = result.source(file, AdapterLanguage::Python, MAX_SOURCE_BYTES) else {
            continue;
        };
        let directory = parent_directory(&file.path);
        if file_name(&file.path) == "__main__.py" {
            index.link_enclosing_initializers(&mut result, &file.path, directory);
        }
        for request in import_requests(&tokenize(content)) {
            match request {
                Ok(request) => index.link(&mut result, &file.path, directory, &request),
                Err(reason) => result.gap(&file.path, reason),
            }
        }
    }
    result
}

pub fn is_python_input(path: &str) -> bool {
    is_python_source(path) || matches!(file_name(path), "pyproject.toml" | "setup.cfg")
}

fn is_python_source(path: &str) -> bool {
    matches!(extension(path).as_str(), "py" | "pyi")
}

impl PythonIndex<'_> {
    fn link(
        &self,
        result: &mut AdapterResult,
        source: &str,
        directory: &str,
        request: &ImportRequest,
    ) {
        let module = match self.resolve(directory, request) {
            Resolution::Module(module) => module,
            Resolution::External(name) => {
                result.node(AdapterNodeKind::External, &name, AdapterLanguage::Python);
                result.edge(
                    (AdapterNodeKind::File, source),
                    (AdapterNodeKind::External, &name),
                    AdapterEdgeKind::Import,
                    AdapterEdgePrecision::Confirmed,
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
                        "Python import {} names {module}, which is a built-in module only on some interpreters, so whether a tracked file shadows it depends on the target interpreter",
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
        let initializers = module
            .initializers
            .iter()
            .map(|path| (AdapterNodeKind::File, path.clone()));
        for (kind, key) in initializers.chain([module.target.node()]) {
            if kind == AdapterNodeKind::File && key == source {
                continue;
            }
            result.node(kind, &key, AdapterLanguage::Python);
            result.edge(
                (AdapterNodeKind::File, source),
                (kind, &key),
                AdapterEdgeKind::Import,
                AdapterEdgePrecision::Confirmed,
            );
        }
    }

    fn link_enclosing_initializers(
        &self,
        result: &mut AdapterResult,
        source: &str,
        directory: &str,
    ) {
        let mut package = directory;
        while !package.is_empty() {
            let Some(initializer) = self.initializer(package) else {
                break;
            };
            result.node(AdapterNodeKind::File, &initializer, AdapterLanguage::Python);
            result.edge(
                (AdapterNodeKind::File, source),
                (AdapterNodeKind::File, &initializer),
                AdapterEdgeKind::Import,
                AdapterEdgePrecision::Confirmed,
            );
            package = parent_directory(package);
        }
    }

    fn initializer(&self, package: &str) -> Option<String> {
        ["__init__.py", "__init__.pyi"]
            .into_iter()
            .filter_map(|init| join(package, init))
            .find(|candidate| self.tracked_paths.contains(candidate))
    }

    fn resolve(&self, directory: &str, request: &ImportRequest) -> Resolution {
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
                .resolve_absolute(directory, qualified.as_deref().unwrap_or(&request.module))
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

    fn resolve_absolute(&self, directory: &str, dotted: &str) -> Option<Resolution> {
        let owner = self
            .projects
            .iter()
            .position(|project| is_within(&project.directory, directory));
        let owned_roots = owner
            .map(|owner| self.projects[owner].roots.as_slice())
            .unwrap_or_default();
        let local = owned_roots
            .iter()
            .map(String::as_str)
            .chain([""])
            .collect::<Vec<_>>();
        if let Some(module) = self.search(&local, dotted) {
            return Some(self.against_script_directory(&local, directory, dotted, module));
        }
        if let Some(sibling) = self.script_sibling(directory, dotted) {
            return Some(sibling);
        }
        let mut foreign = self
            .projects
            .iter()
            .enumerate()
            .filter(|(index, _)| Some(*index) != owner)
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
            return Module::from_segments(vec![target]);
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
            .filter_map(|directory| join(directory, segment))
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

fn import_requests(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut requests = statements(tokens)
        .into_iter()
        .flat_map(|statement| match statement.split_first() {
            Some((Token::Name("import"), rest)) => parse_import(rest),
            Some((Token::Name("from"), rest)) => parse_from(rest),
            Some(_) | None => Vec::new(),
        })
        .map(Ok)
        .collect::<Vec<_>>();
    requests.extend(dynamic_imports(tokens));
    requests
}

fn statements<'t, 'a>(tokens: &'t [Token<'a>]) -> Vec<&'t [Token<'a>]> {
    let mut statements = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Open(_)) {
            depth += 1;
        } else if *token == Token::Close {
            depth = depth.saturating_sub(1);
        } else if matches!(token, Token::Newline | Token::Semicolon)
            || (depth == 0 && *token == Token::Colon)
        {
            statements.push(&tokens[start..index]);
            start = index + 1;
        }
    }
    statements.push(&tokens[start..]);
    statements
}

fn dotted_name(tokens: &[Token<'_>]) -> (String, usize) {
    let mut segments = Vec::new();
    let mut index = 0;
    while let Some(Token::Name(word)) = tokens.get(index) {
        if *word == "import" {
            break;
        }
        segments.push(*word);
        index += 1;
        if tokens.get(index) != Some(&Token::Dot) {
            break;
        }
        index += 1;
    }
    (segments.join("."), index)
}

fn parse_import(rest: &[Token<'_>]) -> Vec<ImportRequest> {
    rest.split(|token| *token == Token::Comma)
        .map(|part| dotted_name(part).0)
        .filter(|module| !module.is_empty())
        .map(|module| ImportRequest {
            level: 0,
            module,
            member: None,
        })
        .collect()
}

fn parse_from(rest: &[Token<'_>]) -> Vec<ImportRequest> {
    let level = rest
        .iter()
        .take_while(|token| **token == Token::Dot)
        .count();
    let (module, used) = dotted_name(&rest[level..]);
    let Some((Token::Name("import"), names)) = rest[level + used..].split_first() else {
        return Vec::new();
    };
    if level == 0 && module.is_empty() {
        return Vec::new();
    }
    if names.contains(&Token::Star) {
        return vec![ImportRequest {
            level,
            module,
            member: None,
        }];
    }
    names
        .split(|token| *token == Token::Comma)
        .filter_map(|part| {
            part.iter().find_map(|token| match token {
                Token::Name(name) => Some(*name),
                Token::Str { .. }
                | Token::Dot
                | Token::Comma
                | Token::Colon
                | Token::Semicolon
                | Token::Star
                | Token::Open(_)
                | Token::Close
                | Token::Newline
                | Token::Other => None,
            })
        })
        .map(|member| ImportRequest {
            level,
            module: module.clone(),
            member: Some(member.to_owned()),
        })
        .collect()
}

fn dynamic_imports(tokens: &[Token<'_>]) -> Vec<Result<ImportRequest, String>> {
    let mut requests = Vec::new();
    for (index, window) in tokens.windows(2).enumerate() {
        let [Token::Name(callee), Token::Open(b'(')] = window else {
            continue;
        };
        let defined = index
            .checked_sub(1)
            .is_some_and(|previous| tokens[previous] == Token::Name("def"));
        if defined || !matches!(*callee, "import_module" | "__import__") {
            continue;
        }
        let literal = match (tokens.get(index + 2), tokens.get(index + 3)) {
            (
                Some(Token::Str {
                    value,
                    formatted: false,
                }),
                Some(Token::Comma | Token::Close),
            ) => Some(*value),
            _ => None,
        };
        requests.push(match literal {
            Some(module) if is_absolute_module(module) => Ok(ImportRequest {
                level: 0,
                module: module.to_owned(),
                member: None,
            }),
            Some(module) => Err(format!("unsupported dynamic import literal: {module}")),
            None => Err(format!(
                "dynamic import with a non-literal module: {callee}"
            )),
        });
    }
    requests
}

fn is_absolute_module(module: &str) -> bool {
    !module.is_empty()
        && module.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_')
        })
}
