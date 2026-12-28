use crate::{
    dependency_graph::{DependencyGraph, DependencyRoot, is_workflow_root_file, sorted_roots},
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::is_repo_rules_path,
    views::{ViewId, Views, ZoneId},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use thiserror::Error;

pub const DEPENDENCY_ANALYZER_VERSION: &str = "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-10";
pub const JS_TS_EXTRACTOR: &str = "js-ts";
pub const RUST_EXTRACTOR: &str = "rust";
pub const RUST_EXTRACTOR_VERSION: &str = "syn@2.0.119+cargo-1";
pub const MAX_ANALYZER_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_INCLUDE_CANDIDATE_BYTES: u64 = 2 * 1024 * 1024;
const INCLUDE_CANDIDATE_EXTENSIONS: &[&str] = &["h", "inc", "in", "s"];
pub const PYTHON_EXTRACTOR: &str = "python";
pub const PYTHON_EXTRACTOR_VERSION: &str = "scope-python-1";
pub const GO_EXTRACTOR: &str = "go";
pub const GO_EXTRACTOR_VERSION: &str = "scope-go-1";
pub const PATH_REF_EXTRACTOR: &str = "path-refs";
pub const PATH_REF_EXTRACTOR_VERSION: &str = "scope-path-refs-1";
pub const POLYGLOT_FAILURE_GAP: &str = "Rust, Python, Go, and path reference dependency analysis did not finish, so only JavaScript and TypeScript dependencies are shown.";
pub const OVERSIZED_SETTINGS_GAP: &str =
    "An import settings file is over 4 MB, so imports cannot be checked.";
const POLYGLOT_EXTRACTOR_VERSIONS: [(&str, &str); 4] = [
    (RUST_EXTRACTOR, RUST_EXTRACTOR_VERSION),
    (PYTHON_EXTRACTOR, PYTHON_EXTRACTOR_VERSION),
    (GO_EXTRACTOR, GO_EXTRACTOR_VERSION),
    (PATH_REF_EXTRACTOR, PATH_REF_EXTRACTOR_VERSION),
];

const LOCKFILE_NAMES: &[&str] = &["npm-shrinkwrap.json", "package-lock.json", "pnpm-lock.yaml"];

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExtractorVersions(BTreeMap<String, String>);

impl ExtractorVersions {
    pub fn js_ts_default() -> Self {
        Self(BTreeMap::from([(
            JS_TS_EXTRACTOR.to_string(),
            DEPENDENCY_ANALYZER_VERSION.to_string(),
        )]))
    }

    pub fn polyglot_default() -> Self {
        let mut versions = Self::js_ts_default();
        versions.0.extend(
            POLYGLOT_EXTRACTOR_VERSIONS
                .iter()
                .map(|(extractor, version)| ((*extractor).to_owned(), (*version).to_owned())),
        );
        versions
    }

    pub fn extractors(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn get(&self, extractor: &str) -> Option<&str> {
        self.0.get(extractor).map(String::as_str)
    }

    pub fn includes_polyglot_extractor(&self) -> bool {
        let polyglot = |extractor: &str| {
            POLYGLOT_EXTRACTOR_VERSIONS
                .iter()
                .any(|(registered, _)| *registered == extractor)
        };
        self.extractors()
            .all(|extractor| extractor == JS_TS_EXTRACTOR || polyglot(extractor))
            && self.extractors().any(polyglot)
    }

    pub fn canonical_key(&self) -> String {
        self.0
            .iter()
            .map(|(extractor, version)| format!("{extractor}={version}"))
            .collect::<Vec<_>>()
            .join(";")
    }
}

impl From<BTreeMap<String, String>> for ExtractorVersions {
    fn from(versions: BTreeMap<String, String>) -> Self {
        Self(versions)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewManifestFile<'a> {
    pub path: &'a ScopePath,
    pub git_oid: &'a str,
    pub git_file_mode: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ViewManifestEntry<'a> {
    pub path: &'a str,
    pub git_oid: &'a str,
    pub git_file_mode: &'a str,
}

pub fn view_manifest_entries<'a>(
    config: &RepoConfig,
    view_id: &ViewId,
    files: impl IntoIterator<Item = ViewManifestFile<'a>>,
) -> Vec<ViewManifestEntry<'a>> {
    let mut entries = files
        .into_iter()
        .filter(|file| config.view_shows_path(view_id, file.path))
        .map(|file| ViewManifestEntry {
            path: file.path.as_str().trim_start_matches('/'),
            git_oid: file.git_oid,
            git_file_mode: file.git_file_mode,
        })
        .collect::<Vec<_>>();
    entries.sort_unstable();
    entries.dedup();
    entries
}

pub fn view_manifest_hash(view_id: &ViewId, entries: &[ViewManifestEntry<'_>]) -> String {
    let mut entries = entries.to_vec();
    entries.sort_unstable();
    entries.dedup();
    let mut digest = ManifestDigest::new(view_id);
    for entry in entries {
        digest.frame(entry.path);
        digest.frame(entry.git_oid);
        digest.frame(entry.git_file_mode);
    }
    digest.finish()
}

pub fn full_view_manifest_hash(view_id: &ViewId, head_oid: &str) -> String {
    let mut digest = ManifestDigest::new(view_id);
    digest.frame("head");
    digest.frame(head_oid);
    digest.finish()
}

struct ManifestDigest(Sha256);

impl ManifestDigest {
    fn new(view_id: &ViewId) -> Self {
        let mut digest = Self(Sha256::new());
        digest.frame(view_id.as_str());
        digest
    }

    fn frame(&mut self, value: &str) {
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value.as_bytes());
    }

    fn finish(self) -> String {
        hex::encode(self.0.finalize())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AnalyzerOutput {
    pub analyzer_version: String,
    pub analyzed_files: Vec<String>,
    pub unsupported_files: Vec<String>,
    pub edges: Vec<DependencyEdge>,
    pub gaps: Vec<DependencyGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_roots: Vec<DependencyRoot>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DependencyEdgeKind {
    Import,
    TypeImport,
    ReExport,
    TypeReExport,
    DynamicImport,
    Require,
    SideEffectImport,
    PackageRoot,
    Dependency,
    DevDependency,
    BuildDependency,
    Module,
    Include,
    CrateReference,
    ExternCrate,
    TestModule,
    TestInclude,
    TestCrateReference,
    TestExternCrate,
    PackageMember,
    ConfigReference,
}

impl DependencyEdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::TypeImport => "type-import",
            Self::ReExport => "re-export",
            Self::TypeReExport => "type-re-export",
            Self::DynamicImport => "dynamic-import",
            Self::Require => "require",
            Self::SideEffectImport => "side-effect-import",
            Self::PackageRoot => "package-root",
            Self::Dependency => "dependency",
            Self::DevDependency => "dev-dependency",
            Self::BuildDependency => "build-dependency",
            Self::Module => "module",
            Self::Include => "include",
            Self::CrateReference => "crate-reference",
            Self::ExternCrate => "extern-crate",
            Self::TestModule => "test-module",
            Self::TestInclude => "test-include",
            Self::TestCrateReference => "test-crate-reference",
            Self::TestExternCrate => "test-extern-crate",
            Self::PackageMember => "package-member",
            Self::ConfigReference => "config-reference",
        }
    }

    pub fn in_test_code(self) -> Self {
        match self {
            Self::Module => Self::TestModule,
            Self::Include => Self::TestInclude,
            Self::CrateReference => Self::TestCrateReference,
            Self::ExternCrate => Self::TestExternCrate,
            Self::Import
            | Self::TypeImport
            | Self::ReExport
            | Self::TypeReExport
            | Self::DynamicImport
            | Self::Require
            | Self::SideEffectImport
            | Self::PackageRoot
            | Self::Dependency
            | Self::DevDependency
            | Self::BuildDependency
            | Self::TestModule
            | Self::TestInclude
            | Self::TestCrateReference
            | Self::TestExternCrate
            | Self::PackageMember
            | Self::ConfigReference => self,
        }
    }

    pub fn is_test_only(self) -> bool {
        match self {
            Self::DevDependency
            | Self::TestModule
            | Self::TestInclude
            | Self::TestCrateReference
            | Self::TestExternCrate => true,
            Self::Import
            | Self::TypeImport
            | Self::ReExport
            | Self::TypeReExport
            | Self::DynamicImport
            | Self::Require
            | Self::SideEffectImport
            | Self::PackageRoot
            | Self::Dependency
            | Self::BuildDependency
            | Self::Module
            | Self::Include
            | Self::CrateReference
            | Self::ExternCrate
            | Self::PackageMember
            | Self::ConfigReference => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DependencyEdge {
    pub source_path: String,
    pub target_path: String,
    pub kind: DependencyEdgeKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DependencyGap {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoredDependencyAnalysis {
    pub commit_oid: String,
    pub analyzer_version: String,
    pub analyzed_files: Vec<String>,
    pub unsupported_files: Vec<String>,
    pub edges: Vec<DependencyEdge>,
    pub gaps: Vec<DependencyGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_roots: Vec<DependencyRoot>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyCrossingSeverity {
    Anyone,
    Assigned,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyFinding {
    pub source_path: String,
    pub target_path: String,
    pub source_label: ZoneId,
    pub target_label: ZoneId,
    pub exposed_views: Vec<ViewId>,
    pub severity: DependencyCrossingSeverity,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyReport {
    pub commit_oid: String,
    pub analyzer_version: String,
    pub analyzed_file_count: usize,
    pub unsupported_files: Vec<String>,
    pub gaps: Vec<DependencyGap>,
    pub findings: Vec<DependencyFinding>,
    pub crossing_count: usize,
    pub affected_source_count: usize,
    pub anyone_crossing_count: usize,
}

impl DependencyReport {
    pub fn is_unsupported(&self) -> bool {
        self.analyzed_file_count == 0
            && !self.unsupported_files.is_empty()
            && self.crossing_count == 0
            && self.gaps.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyCheckStatus {
    Pending,
    Ready,
    Updating,
    Failed,
    Unsupported,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum DependencyAnalysisError {
    #[error("dependency analysis commit OID is required")]
    MissingCommit,
    #[error("dependency analyzer version is required")]
    MissingAnalyzerVersion,
    #[error("dependency path must be normalized and repository-relative: {0}")]
    InvalidPath(String),
    #[error("dependency coverage gap reason is required")]
    MissingGapReason,
    #[error("dependency what-if target zone is not configured: {0}")]
    UnknownZone(ZoneId),
    #[error("dependency view is not configured: {0}")]
    UnknownView(ViewId),
}

impl StoredDependencyAnalysis {
    pub fn from_output(
        commit_oid: impl Into<String>,
        output: AnalyzerOutput,
    ) -> Result<Self, DependencyAnalysisError> {
        let commit_oid = commit_oid.into();
        if commit_oid.trim().is_empty() {
            return Err(DependencyAnalysisError::MissingCommit);
        }
        if output.analyzer_version.trim().is_empty() {
            return Err(DependencyAnalysisError::MissingAnalyzerVersion);
        }

        let analyzed_files = normalized_paths(output.analyzed_files)?;
        let unsupported_files = normalized_paths(output.unsupported_files)?;
        let mut edges = output.edges;
        for edge in &edges {
            dependency_scope_path(&edge.source_path)?;
            dependency_scope_path(&edge.target_path)?;
        }
        edges.sort();
        edges.dedup();

        let mut gaps = output.gaps;
        for gap in &gaps {
            if gap.path != "." {
                dependency_scope_path(&gap.path)?;
            }
            if gap.reason.trim().is_empty() {
                return Err(DependencyAnalysisError::MissingGapReason);
            }
        }
        gaps.sort();
        gaps.dedup();

        for root in &output.discovered_roots {
            dependency_scope_path(&root.path)?;
        }

        Ok(Self {
            commit_oid,
            analyzer_version: output.analyzer_version,
            analyzed_files,
            unsupported_files,
            edges,
            gaps,
            discovered_roots: sorted_roots(output.discovered_roots),
        })
    }
}

pub fn is_analyzer_input(path: &str) -> bool {
    analyzer_language(path).is_some()
}

fn is_skipped_data_file(path: &str, size_bytes: u64) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    size_bytes > MAX_ANALYZER_FILE_BYTES
        && matches!(analyzer_language(path), Some("json" | "html"))
        && name != "package.json"
        && !name.starts_with("tsconfig")
        && !name.starts_with("jsconfig")
}

pub fn is_snapshot_materialized_input(path: &str, size_bytes: u64) -> bool {
    (is_analyzer_input(path) && !is_skipped_data_file(path, size_bytes))
        || is_workflow_root_file(path)
        || (is_include_candidate(path) && size_bytes <= MAX_INCLUDE_CANDIDATE_BYTES)
}

fn is_include_candidate(path: &str) -> bool {
    path == "vendor/modules.txt"
        || path.ends_with("/vendor/modules.txt")
        || Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                INCLUDE_CANDIDATE_EXTENSIONS
                    .iter()
                    .any(|candidate| extension.eq_ignore_ascii_case(candidate))
            })
}

pub fn analyzer_language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if LOCKFILE_NAMES.contains(&name) {
        return None;
    }
    if name.eq_ignore_ascii_case("Cargo.toml") || name == "pyproject.toml" {
        return Some("toml");
    }
    match name {
        "setup.cfg" => return Some("ini"),
        "go.mod" => return Some("go-mod"),
        "go.work" => return Some("go-work"),
        "Makefile" | "makefile" | "GNUmakefile" => return Some("make"),
        _ => {}
    }
    if name.starts_with("Dockerfile") || name.starts_with("Containerfile") {
        return Some("dockerfile");
    }
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "ts" | "tsx" | "mts" | "cts" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "json" | "jsonc" => Some("json"),
        "rs" => Some("rust"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "dockerfile" => Some("dockerfile"),
        "mk" => Some("make"),
        "sh" | "bash" | "zsh" => Some("shell"),
        "css" => Some("css"),
        "scss" => Some("scss"),
        "html" | "htm" => Some("html"),
        "toml" => Some("toml"),
        "yaml" | "yml" => Some("yaml"),
        _ => None,
    }
}

pub fn evaluate_dependency_analysis(
    analysis: &StoredDependencyAnalysis,
    config: &RepoConfig,
) -> Result<DependencyReport, DependencyAnalysisError> {
    DependencyGraph::from_analysis(analysis).dependency_report(&analysis.analyzer_version, config)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LabeledPath {
    pub(crate) label: ZoneId,
    pub(crate) readers: u64,
}

impl LabeledPath {
    pub(crate) fn new(config: &RepoConfig, path: &str) -> Result<Self, DependencyAnalysisError> {
        Self::in_zone(config.views(), path, |path| config.label_for_path(path))
    }

    pub(crate) fn in_zone(
        views: &Views,
        path: &str,
        zone_of: impl Fn(&ScopePath) -> ZoneId,
    ) -> Result<Self, DependencyAnalysisError> {
        let scope_path = dependency_scope_path(path)?;
        let label = zone_of(&scope_path);
        let readers = if is_repo_rules_path(&scope_path) {
            all_views_mask(views)
        } else {
            views.zone_reader_mask(&label)
        };
        Ok(Self { label, readers })
    }
}

pub(crate) fn anyone_mask(views: &Views) -> u64 {
    views.anyone().map_or(0, |anyone| views.view_mask(anyone))
}

pub(crate) fn crossing_severity(exposed: u64, anyone: u64) -> DependencyCrossingSeverity {
    if exposed & anyone != 0 {
        DependencyCrossingSeverity::Anyone
    } else {
        DependencyCrossingSeverity::Assigned
    }
}

fn all_views_mask(views: &Views) -> u64 {
    views
        .iter()
        .fold(0, |mask, definition| mask | views.view_mask(&definition.id))
}

fn normalized_paths(paths: Vec<String>) -> Result<Vec<String>, DependencyAnalysisError> {
    let paths = paths.into_iter().collect::<BTreeSet<_>>();
    for path in &paths {
        dependency_scope_path(path)?;
    }
    Ok(paths.into_iter().collect())
}

pub(crate) fn dependency_scope_path(path: &str) -> Result<ScopePath, DependencyAnalysisError> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.ends_with('/') {
        return Err(DependencyAnalysisError::InvalidPath(path.to_string()));
    }
    let scope_path = ScopePath::parse(format!("/{path}"))
        .map_err(|_| DependencyAnalysisError::InvalidPath(path.to_string()))?;
    if scope_path.as_str().strip_prefix('/') != Some(path) {
        return Err(DependencyAnalysisError::InvalidPath(path.to_string()));
    }
    Ok(scope_path)
}

#[cfg(test)]
mod tests;
