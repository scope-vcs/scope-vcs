use crate::{
    jsonc, limits,
    paths::{file_name, join_relative, normalize_lexically, parent_directory, resolve_lexically},
    snapshot::{Inventory, absolute_snapshot_path},
};
use scope_domain::dependency_analysis::{OVERSIZED_SETTINGS_GAP, is_analyzer_input};
use serde_json::{Map, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub(crate) type ConfigGroups = BTreeMap<Option<String>, Vec<String>>;

pub(crate) struct ResolutionConfig {
    pub(crate) path_patterns: Vec<String>,
    pub(crate) path_aliases: Vec<PathAlias>,
    pub(crate) module_directories: Vec<PathBuf>,
    pub(crate) root_dirs: Vec<PathBuf>,
    pub(crate) module_suffixes: Vec<String>,
}

impl ResolutionConfig {
    fn new(
        validated: CompilerOptions,
        resolver_options: &CompilerOptions,
        config_directory: &Path,
    ) -> Self {
        let (module_patterns, mut path_aliases): (Vec<_>, Vec<_>) =
            path_aliases(resolver_options, config_directory)
                .into_iter()
                .partition(|alias| alias.pattern == "*");
        let mut module_directories = module_patterns
            .iter()
            .flat_map(|alias| &alias.targets)
            .filter_map(|target| {
                target
                    .strip_suffix("/*")
                    .or_else(|| target.strip_suffix("\\*"))
                    .map(PathBuf::from)
            })
            .collect::<Vec<_>>();
        if let Some(BaseUrl::Directory(base_url)) = &resolver_options.base_url
            && !module_directories.contains(base_url)
        {
            module_directories.push(base_url.clone());
        }
        path_aliases.sort_by_key(|alias| Reverse(wildcard_prefix_length(&alias.pattern)));
        Self {
            path_patterns: validated
                .paths
                .into_iter()
                .flatten()
                .map(|(pattern, _)| pattern)
                .collect(),
            path_aliases,
            module_directories,
            root_dirs: validated.root_dirs.unwrap_or_default(),
            module_suffixes: validated.module_suffixes.unwrap_or_default(),
        }
    }

    pub(crate) fn claims(&self, specifier: &str) -> bool {
        self.path_patterns
            .iter()
            .any(|pattern| matches_path_pattern(pattern, specifier))
    }

    pub(crate) fn alias_targets(&self, specifier: &str) -> Option<Vec<String>> {
        let (path, query_and_fragment) = split_request(specifier);
        let targets = self
            .path_aliases
            .iter()
            .find_map(|alias| alias.substitute(path))?;
        Some(
            targets
                .into_iter()
                .map(|target| {
                    let target = normalize_lexically(Path::new(&target));
                    format!("{}{query_and_fragment}", target.to_string_lossy())
                })
                .collect(),
        )
    }

    pub(crate) fn root_dir_candidates(&self, candidate: &Path) -> Vec<PathBuf> {
        let Some(original) = self
            .root_dirs
            .iter()
            .filter(|directory| candidate.starts_with(directory))
            .fold(None, |longest: Option<&PathBuf>, directory| match longest {
                Some(longest) if longest.as_os_str().len() >= directory.as_os_str().len() => {
                    Some(longest)
                }
                _ => Some(directory),
            })
        else {
            return Vec::new();
        };
        let Ok(relative) = candidate.strip_prefix(original) else {
            return Vec::new();
        };
        self.root_dirs
            .iter()
            .filter(|directory| *directory != original)
            .map(|directory| directory.join(relative))
            .collect()
    }
}

impl PathAlias {
    fn substitute(&self, specifier: &str) -> Option<Vec<String>> {
        let pattern = self.pattern.as_str();
        if let Some(remaining) = specifier.strip_prefix(pattern)
            && (remaining.is_empty() || remaining.starts_with('/'))
        {
            return Some(
                self.targets
                    .iter()
                    .map(|target| format!("{target}{remaining}"))
                    .collect(),
            );
        }
        let (prefix, suffix) = pattern.split_once('*')?;
        if suffix.contains('*') || !specifier.starts_with(prefix) || !specifier.ends_with(suffix) {
            return None;
        }
        let captured = specifier
            .get(prefix.len()..specifier.len() - suffix.len())
            .unwrap_or_default();
        Some(
            self.targets
                .iter()
                .map(|target| target.replacen('*', captured, 1))
                .collect(),
        )
    }
}

fn split_request(specifier: &str) -> (&str, &str) {
    let path_start = usize::from(specifier.starts_with('#'));
    let path_end = specifier[path_start..]
        .find(['?', '#'])
        .map_or(specifier.len(), |index| path_start + index);
    specifier.split_at(path_end)
}

fn matches_path_pattern(pattern: &str, specifier: &str) -> bool {
    let parts = pattern.split('*').collect::<Vec<_>>();
    let [first, middle @ .., last] = parts.as_slice() else {
        return pattern == specifier;
    };
    let Some(mut rest) = specifier.strip_prefix(first) else {
        return false;
    };
    for part in middle {
        let Some(index) = rest.find(part) else {
            return false;
        };
        rest = &rest[index + part.len()..];
    }
    rest.ends_with(last)
}

pub(crate) struct PathAlias {
    pub(crate) pattern: String,
    pub(crate) targets: Vec<String>,
}

type PathMappings = Vec<(String, Vec<String>)>;

pub(crate) fn group_sources_by_config(
    sources: &[String],
    configs: &[String],
) -> Result<ConfigGroups, String> {
    let mut by_directory: BTreeMap<&str, &str> = BTreeMap::new();
    for config in configs {
        let directory = parent_directory(config);
        let preferred = by_directory.get(directory).is_none_or(|current| {
            (config_rank(config), config.as_str()) < (config_rank(current), current)
        });
        if preferred {
            by_directory.insert(directory, config);
        }
    }

    let mut groups = ConfigGroups::new();
    for source in sources {
        let mut directory = parent_directory(source);
        let selected = loop {
            if let Some(config) = by_directory.get(directory) {
                break Some((*config).to_owned());
            }
            if directory == "." {
                break None;
            }
            directory = parent_directory(directory);
        };
        groups.entry(selected).or_default().push(source.clone());
    }

    if groups.keys().flatten().count() > limits::MAX_CONFIGS {
        return Err(format!(
            "TypeScript config limit exceeded ({})",
            limits::MAX_CONFIGS
        ));
    }
    Ok(groups)
}

fn config_rank(path: &str) -> u8 {
    match file_name(path) {
        "tsconfig.json" => 0,
        "jsconfig.json" => 1,
        name if name.starts_with("tsconfig.") => 2,
        _ => 3,
    }
}

pub(crate) struct ConfigLoader<'a> {
    inventory: &'a Inventory,
    visiting: Vec<String>,
    loaded: HashMap<String, LoadedConfig>,
}

struct LoadedConfig {
    merged: CompilerOptions,
    own: CompilerOptions,
    extends: Vec<String>,
}

impl<'a> ConfigLoader<'a> {
    pub(crate) fn new(inventory: &'a Inventory) -> Self {
        Self {
            inventory,
            visiting: Vec::new(),
            loaded: HashMap::new(),
        }
    }

    pub(crate) fn resolution_config(
        &mut self,
        config_path: &str,
    ) -> Result<ResolutionConfig, String> {
        let invalid = |reason| format!("invalid TypeScript config: {reason}");
        let validated = self.load(config_path).map_err(invalid)?;
        let resolver_options = self.resolver_options(config_path, &mut HashSet::new());
        let config_directory = config_directory(&self.inventory.root, config_path);
        check_alias_targets(&self.inventory.root, &resolver_options, &config_directory)
            .map_err(invalid)?;
        Ok(ResolutionConfig::new(
            validated,
            &resolver_options,
            &config_directory,
        ))
    }

    fn resolver_options<'p>(
        &'p self,
        config_path: &'p str,
        visited: &mut HashSet<&'p str>,
    ) -> CompilerOptions {
        if !visited.insert(config_path) {
            return CompilerOptions::default();
        }
        let config = &self.loaded[config_path];
        config
            .extends
            .iter()
            .fold(CompilerOptions::default(), |inherited, extended| {
                inherited.extended_by(self.resolver_options(extended, visited))
            })
            .extended_by(config.own.clone())
    }

    fn load(&mut self, config_path: &str) -> Result<CompilerOptions, String> {
        if let Some(loaded) = self.loaded.get(config_path) {
            return Ok(loaded.merged.clone());
        }
        if self.visiting.iter().any(|visiting| visiting == config_path) {
            return Err(format!("extended config cycle at {config_path}"));
        }
        if self.visiting.len() >= limits::MAX_CONFIGS {
            return Err(format!(
                "extended config depth limit exceeded ({})",
                limits::MAX_CONFIGS
            ));
        }
        self.visiting.push(config_path.to_owned());
        let loaded = self.load_uncached(config_path);
        self.visiting.pop();
        let loaded = loaded?;
        let merged = loaded.merged.clone();
        self.loaded.insert(config_path.to_owned(), loaded);
        Ok(merged)
    }
}

#[derive(Clone, Default)]
struct CompilerOptions {
    base_url: Option<BaseUrl>,
    paths: Option<PathMappings>,
    root_dirs: Option<Vec<PathBuf>>,
    module_suffixes: Option<Vec<String>>,
}

#[derive(Clone)]
enum BaseUrl {
    ConfigDirectory,
    Directory(PathBuf),
}

impl CompilerOptions {
    fn extended_by(self, child: Self) -> Self {
        Self {
            base_url: child.base_url.or(self.base_url),
            paths: child.paths.or(self.paths),
            root_dirs: child.root_dirs.or(self.root_dirs),
            module_suffixes: child.module_suffixes.or(self.module_suffixes),
        }
    }
}

fn config_directory(root: &Path, config_path: &str) -> PathBuf {
    root.join(parent_directory(config_path))
}

fn path_aliases(options: &CompilerOptions, config_directory: &Path) -> Vec<PathAlias> {
    let base = match &options.base_url {
        Some(BaseUrl::Directory(directory)) => directory,
        _ => config_directory,
    };
    let config_directory = config_directory.to_string_lossy();
    options
        .paths
        .iter()
        .flatten()
        .map(|(pattern, targets)| PathAlias {
            pattern: pattern.clone(),
            targets: targets
                .iter()
                .map(|target| {
                    resolve_lexically(base, target.replace("${configDir}", &config_directory))
                        .to_string_lossy()
                        .into_owned()
                })
                .collect(),
        })
        .collect()
}

fn check_alias_targets(
    root: &Path,
    options: &CompilerOptions,
    config_directory: &Path,
) -> Result<(), String> {
    for alias in path_aliases(options, config_directory) {
        for target in alias.targets {
            absolute_snapshot_path(root, target.replace('*', "segment"))?;
        }
    }
    Ok(())
}

fn wildcard_prefix_length(pattern: &str) -> usize {
    pattern.find('*').unwrap_or(pattern.len())
}

impl ConfigLoader<'_> {
    fn load_uncached(&mut self, config_path: &str) -> Result<LoadedConfig, String> {
        let inventory = self.inventory;
        let root = &inventory.root;
        if is_analyzer_input(config_path) && !inventory.materialized_files.contains(config_path) {
            return Err(OVERSIZED_SETTINGS_GAP.into());
        }
        let config_file = inventory.materialized_path(config_path)?;
        let config =
            read_config(&config_file).ok_or_else(|| format!("malformed JSONC at {config_path}"))?;
        let compiler_options = match config.values.get("compilerOptions") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(options)) => options.clone(),
            Some(_) => return Err("compilerOptions must be an object".into()),
        };
        validate_compiler_options(&compiler_options)?;

        let mut inherited = CompilerOptions::default();
        let mut extends = Vec::new();
        for extended in extends_values(&config.values)? {
            let extended_path = self.resolve_extended(config_path, &extended)?;
            inherited = inherited.extended_by(self.load(&extended_path)?);
            extends.push(extended_path);
        }

        let mut own = CompilerOptions::default();
        let config_directory = config_directory(root, config_path);
        if let Some(base_url) = compiler_options.get("baseUrl").and_then(Value::as_str) {
            own.base_url = Some(if base_url.is_empty() {
                BaseUrl::ConfigDirectory
            } else {
                let directory = resolve_lexically(&config_directory, base_url);
                absolute_snapshot_path(root, &directory)?;
                BaseUrl::Directory(directory)
            });
        }
        if let Some(root_dirs) = string_array(&compiler_options, "rootDirs") {
            let root_dirs = root_dirs
                .into_iter()
                .map(|directory| {
                    absolute_snapshot_path(root, resolve_lexically(&config_directory, directory))
                })
                .collect::<Result<Vec<_>, _>>()?;
            own.root_dirs = Some(root_dirs);
        }
        if let Some(module_suffixes) = string_array(&compiler_options, "moduleSuffixes") {
            own.module_suffixes = Some(module_suffixes);
        }
        if compiler_options.contains_key("paths") {
            own.paths = Some(config.path_mappings);
        }

        let merged = inherited.extended_by(own.clone());
        check_alias_targets(root, &merged, &config_directory)?;
        Ok(LoadedConfig {
            merged,
            own,
            extends,
        })
    }

    fn resolve_extended(&self, current: &str, requested: &str) -> Result<String, String> {
        if requested.starts_with('/') {
            return Err(format!("extended config escapes snapshot: {requested}"));
        }
        let base = join_relative(parent_directory(current), requested);
        if base == ".." || base.starts_with("../") {
            return Err(format!("extended config escapes snapshot: {requested}"));
        }
        let nested = join_relative(&base, "tsconfig.json");
        let with_extension = format!("{base}.json");
        let candidates = if requested.contains(".json") {
            [base, with_extension, nested]
        } else {
            [with_extension, base, nested]
        };
        if let Some(found) = candidates
            .into_iter()
            .find(|candidate| self.inventory.all_files.contains(candidate))
        {
            return Ok(found);
        }
        if !requested.starts_with('.') {
            return Err(format!(
                "package-based extended config is unavailable: {requested}"
            ));
        }
        Err(format!("extended config is missing: {requested}"))
    }
}

struct ConfigDocument {
    values: Map<String, Value>,
    path_mappings: PathMappings,
}

fn read_config(path: &Path) -> Option<ConfigDocument> {
    let mut text = fs::read_to_string(path).ok()?;
    if jsonc::has_hash_comment(&text) {
        return None;
    }
    json_strip_comments::strip(&mut text).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let Value::Object(values) = serde_json::from_str(text).ok()? else {
        return None;
    };
    let path_mappings = match values
        .get("compilerOptions")
        .and_then(|options| options.get("paths"))
    {
        Some(_) => jsonc::ordered_path_mappings(text)?,
        None => Vec::new(),
    };
    Some(ConfigDocument {
        values,
        path_mappings,
    })
}

fn extends_values(config: &Map<String, Value>) -> Result<Vec<String>, String> {
    match config.get("extends") {
        None => Ok(Vec::new()),
        Some(Value::String(value)) => Ok(vec![value.clone()]),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(extends_error),
        Some(_) => Err(extends_error()),
    }
}

fn extends_error() -> String {
    "extends must be a string or an array of strings".into()
}

fn validate_compiler_options(options: &Map<String, Value>) -> Result<(), String> {
    if options
        .get("baseUrl")
        .is_some_and(|value| !value.is_string())
    {
        return Err("baseUrl must be a string".into());
    }
    if let Some(paths) = options.get("paths") {
        let paths = paths.as_object().ok_or("paths must be an object")?;
        for (pattern, targets) in paths {
            let valid = targets
                .as_array()
                .is_some_and(|targets| !targets.is_empty() && targets.iter().all(Value::is_string));
            if !valid {
                return Err(format!(
                    "paths mapping must contain string targets: {pattern}"
                ));
            }
        }
    }
    for option in ["rootDirs", "moduleSuffixes"] {
        let valid = options.get(option).is_none_or(|value| {
            value
                .as_array()
                .is_some_and(|values| values.iter().all(Value::is_string))
        });
        if !valid {
            return Err(format!("{option} must be an array of strings"));
        }
    }
    if string_array(options, "moduleSuffixes")
        .is_some_and(|suffixes| suffixes.iter().any(|suffix| suffix.contains(['/', '\\'])))
    {
        return Err("moduleSuffixes cannot contain path separators".into());
    }
    Ok(())
}

fn string_array(options: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    options.get(key)?.as_array().map(|values| {
        values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}
