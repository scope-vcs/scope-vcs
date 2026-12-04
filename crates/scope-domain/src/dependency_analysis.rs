use crate::{
    dependency_graph::{DependencyRoot, is_workflow_root_file, sorted_roots},
    policy::ScopePath,
    repo_config::RepoConfig,
    repo_control::is_repo_rules_path,
    views::{ViewId, Views},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};
use thiserror::Error;

pub const DEPENDENCY_ANALYZER_VERSION: &str = "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-7";
pub const JS_TS_EXTRACTOR: &str = "js-ts";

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

    pub fn get(&self, extractor: &str) -> Option<&str> {
        self.0.get(extractor).map(String::as_str)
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

pub fn view_manifest_hash(view_id: &ViewId, entries: &[(&str, &str)]) -> String {
    let mut entries = entries.to_vec();
    entries.sort_unstable();
    entries.dedup();
    let mut digest = Sha256::new();
    let mut frame = |value: &str| {
        digest.update((value.len() as u64).to_le_bytes());
        digest.update(value.as_bytes());
    };
    frame(view_id.as_str());
    for (path, oid) in entries {
        frame(path);
        frame(oid);
    }
    hex::encode(digest.finalize())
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
    pub source_label: ViewId,
    pub target_label: ViewId,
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
    pub affected_source_count: usize,
    pub anyone_crossing_count: usize,
}

impl DependencyReport {
    pub fn is_unsupported(&self) -> bool {
        self.analyzed_file_count == 0
            && !self.unsupported_files.is_empty()
            && self.findings.is_empty()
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyCheck {
    pub status: DependencyCheckStatus,
    pub report: Option<DependencyReport>,
    pub error: Option<String>,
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
    #[error("dependency what-if target view is not configured: {0}")]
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
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "json" | "jsonc"
            )
        })
}

pub fn is_snapshot_materialized_input(path: &str) -> bool {
    is_analyzer_input(path) || is_workflow_root_file(path)
}

pub fn analyzer_language(path: &str) -> Option<&'static str> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "ts" | "tsx" | "mts" | "cts" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "json" | "jsonc" => Some("json"),
        _ => None,
    }
}

pub fn evaluate_dependency_analysis(
    analysis: &StoredDependencyAnalysis,
    config: &RepoConfig,
) -> Result<DependencyReport, DependencyAnalysisError> {
    let views = config.views();
    let anyone = anyone_mask(views);
    let mut labels = HashMap::<&str, LabeledPath>::new();
    for path in analysis
        .edges
        .iter()
        .flat_map(|edge| [edge.source_path.as_str(), edge.target_path.as_str()])
    {
        if !labels.contains_key(path) {
            labels.insert(path, LabeledPath::new(config, path)?);
        }
    }
    let mut findings = Vec::new();
    for edge in &analysis.edges {
        let (Some(source), Some(target)) = (
            labels.get(edge.source_path.as_str()),
            labels.get(edge.target_path.as_str()),
        ) else {
            continue;
        };
        let exposed = source.readers & !target.readers;
        if exposed == 0 {
            continue;
        }
        findings.push(DependencyFinding {
            source_path: edge.source_path.clone(),
            target_path: edge.target_path.clone(),
            source_label: source.label.clone(),
            target_label: target.label.clone(),
            exposed_views: views.views_in_mask(exposed).into_iter().cloned().collect(),
            severity: crossing_severity(exposed, anyone),
        });
    }
    findings.sort_by(|left, right| {
        (left.severity, &left.source_path, &left.target_path).cmp(&(
            right.severity,
            &right.source_path,
            &right.target_path,
        ))
    });
    findings.dedup_by(|left, right| {
        left.source_path == right.source_path && left.target_path == right.target_path
    });
    let affected_source_count = findings
        .iter()
        .map(|finding| finding.source_path.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let anyone_crossing_count = findings
        .iter()
        .filter(|finding| finding.severity == DependencyCrossingSeverity::Anyone)
        .count();

    Ok(DependencyReport {
        commit_oid: analysis.commit_oid.clone(),
        analyzer_version: analysis.analyzer_version.clone(),
        analyzed_file_count: analysis.analyzed_files.len(),
        unsupported_files: analysis.unsupported_files.clone(),
        gaps: analysis.gaps.clone(),
        findings,
        affected_source_count,
        anyone_crossing_count,
    })
}

pub(crate) struct LabeledPath {
    pub(crate) label: ViewId,
    pub(crate) readers: u16,
}

impl LabeledPath {
    pub(crate) fn new(config: &RepoConfig, path: &str) -> Result<Self, DependencyAnalysisError> {
        let scope_path = dependency_scope_path(path)?;
        let views = config.views();
        let label = config.label_for_path(&scope_path);
        let readers = if is_repo_rules_path(&scope_path) {
            all_views_mask(views)
        } else {
            views.reader_mask(&label)
        };
        Ok(Self { label, readers })
    }
}

pub(crate) fn anyone_mask(views: &Views) -> u16 {
    views.anyone().map_or(0, |anyone| views.view_mask(anyone))
}

pub(crate) fn crossing_severity(exposed: u16, anyone: u16) -> DependencyCrossingSeverity {
    if exposed & anyone != 0 {
        DependencyCrossingSeverity::Anyone
    } else {
        DependencyCrossingSeverity::Assigned
    }
}

fn all_views_mask(views: &Views) -> u16 {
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
mod tests {
    use super::*;
    use crate::{dependency_graph::DependencyRootKind, repo_config::RepoConfigFileRule};

    fn config() -> RepoConfig {
        let mut config = RepoConfig::with_default_view(ViewId::public());
        config.files.rules.push(RepoConfigFileRule {
            path: "/private/**".into(),
            view: ViewId::private(),
        });
        config
    }

    fn analysis(edges: Vec<DependencyEdge>) -> StoredDependencyAnalysis {
        StoredDependencyAnalysis::from_output(
            "a".repeat(40),
            AnalyzerOutput {
                analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
                analyzed_files: vec![
                    "public/a.ts".into(),
                    "public/b.ts".into(),
                    "private/c.ts".into(),
                    "private/d.ts".into(),
                ],
                unsupported_files: vec!["src/main.rs".into()],
                edges,
                gaps: vec![DependencyGap {
                    path: ".".into(),
                    reason: "snapshot inventory incomplete".into(),
                }],
                discovered_roots: Vec::new(),
            },
        )
        .unwrap()
    }

    fn edge(source: &str, target: &str, kind: DependencyEdgeKind) -> DependencyEdge {
        DependencyEdge {
            source_path: source.into(),
            target_path: target.into(),
            kind,
        }
    }

    fn view(id: &str) -> ViewId {
        ViewId::parse(id).unwrap()
    }

    #[test]
    fn reports_only_direct_edges_that_expose_a_target_to_anyone() {
        let report = evaluate_dependency_analysis(
            &analysis(vec![
                edge("public/a.ts", "public/b.ts", DependencyEdgeKind::Import),
                edge("public/b.ts", "private/c.ts", DependencyEdgeKind::Import),
                edge("private/c.ts", "private/d.ts", DependencyEdgeKind::Import),
                edge("private/d.ts", "public/a.ts", DependencyEdgeKind::Import),
            ]),
            &config(),
        )
        .unwrap();

        assert_eq!(
            report.findings,
            vec![DependencyFinding {
                source_path: "public/b.ts".into(),
                target_path: "private/c.ts".into(),
                source_label: ViewId::public(),
                target_label: ViewId::private(),
                exposed_views: vec![ViewId::public()],
                severity: DependencyCrossingSeverity::Anyone,
            }]
        );
        assert_eq!(report.affected_source_count, 1);
        assert_eq!(report.anyone_crossing_count, 1);
        assert_eq!(report.gaps[0].path, ".");
    }

    #[test]
    fn custom_views_report_sibling_crossings_after_anyone_crossings() {
        let config = RepoConfig::parse_json(
            br#"{
                "kind": "scope.repo-config",
                "version": 4,
                "views": [
                    {"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                    {"id":"public","name":"Public","includes":[],"readers":"anyone"},
                    {"id":"partners","name":"Partners","includes":["public"],"readers":"assigned"},
                    {"id":"contractors","name":"Contractors","includes":["public"],"readers":"assigned"},
                    {"id":"auditors","name":"Auditors","includes":[],"readers":"assigned"}
                ],
                "files": {
                    "default": "public",
                    "rules": [
                        {"path":"/partners/**","view":"partners"},
                        {"path":"/contractors/**","view":"contractors"}
                    ]
                }
            }"#,
        )
        .unwrap();
        let analysis = analysis(vec![
            edge(
                "partners/b.ts",
                "contractors/c.ts",
                DependencyEdgeKind::Import,
            ),
            edge(
                "contractors/c.ts",
                "public/a.ts",
                DependencyEdgeKind::Import,
            ),
            edge(".scope/RULES.md", "public/a.ts", DependencyEdgeKind::Import),
            edge("public/a.ts", "partners/b.ts", DependencyEdgeKind::Import),
        ]);

        let report = evaluate_dependency_analysis(&analysis, &config).unwrap();

        assert_eq!(
            report.findings,
            vec![
                DependencyFinding {
                    source_path: "public/a.ts".into(),
                    target_path: "partners/b.ts".into(),
                    source_label: view("public"),
                    target_label: view("partners"),
                    exposed_views: vec![view("public"), view("contractors")],
                    severity: DependencyCrossingSeverity::Anyone,
                },
                DependencyFinding {
                    source_path: ".scope/RULES.md".into(),
                    target_path: "public/a.ts".into(),
                    source_label: view("public"),
                    target_label: view("public"),
                    exposed_views: vec![view("auditors")],
                    severity: DependencyCrossingSeverity::Assigned,
                },
                DependencyFinding {
                    source_path: "partners/b.ts".into(),
                    target_path: "contractors/c.ts".into(),
                    source_label: view("partners"),
                    target_label: view("contractors"),
                    exposed_views: vec![view("partners")],
                    severity: DependencyCrossingSeverity::Assigned,
                },
            ]
        );
        assert_eq!(report.affected_source_count, 3);
        assert_eq!(report.anyone_crossing_count, 1);
    }

    #[test]
    fn retains_edge_kinds_but_deduplicates_report_pairs_and_source_count() {
        let analysis = analysis(vec![
            edge("public/a.ts", "private/c.ts", DependencyEdgeKind::Import),
            edge(
                "public/a.ts",
                "private/c.ts",
                DependencyEdgeKind::TypeImport,
            ),
            edge("public/a.ts", "private/d.ts", DependencyEdgeKind::ReExport),
        ]);
        assert_eq!(analysis.edges.len(), 3);

        let report = evaluate_dependency_analysis(&analysis, &config()).unwrap();
        assert_eq!(report.findings.len(), 2);
        assert_eq!(report.affected_source_count, 1);
        assert_eq!(report.anyone_crossing_count, 2);
    }

    #[test]
    fn unsupported_means_nothing_was_analyzed_and_nothing_was_reported() {
        let output = |analyzed: Vec<String>, gaps: Vec<DependencyGap>| AnalyzerOutput {
            analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
            analyzed_files: analyzed,
            unsupported_files: vec!["src/main.rs".into()],
            edges: Vec::new(),
            gaps,
            discovered_roots: Vec::new(),
        };
        let report = |output| {
            let analysis = StoredDependencyAnalysis::from_output("a".repeat(40), output).unwrap();
            evaluate_dependency_analysis(&analysis, &config()).unwrap()
        };

        assert!(report(output(Vec::new(), Vec::new())).is_unsupported());
        assert!(!report(output(vec!["public/a.ts".into()], Vec::new())).is_unsupported());
        let gap = DependencyGap {
            path: ".".into(),
            reason: "project configuration unreadable".into(),
        };
        assert!(!report(output(Vec::new(), vec![gap])).is_unsupported());
    }

    #[test]
    fn edge_kinds_round_trip_the_analyzer_vocabulary() {
        for (kind, wire) in [
            (DependencyEdgeKind::Import, "import"),
            (DependencyEdgeKind::TypeImport, "type-import"),
            (DependencyEdgeKind::ReExport, "re-export"),
            (DependencyEdgeKind::TypeReExport, "type-re-export"),
            (DependencyEdgeKind::DynamicImport, "dynamic-import"),
            (DependencyEdgeKind::Require, "require"),
            (DependencyEdgeKind::SideEffectImport, "side-effect-import"),
        ] {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{wire}\""));
            assert_eq!(
                serde_json::from_str::<DependencyEdgeKind>(&json).unwrap(),
                kind
            );
        }
        assert!(serde_json::from_str::<DependencyEdgeKind>("\"weak-import\"").is_err());
    }

    #[test]
    fn rejects_non_normalized_or_absolute_analyzer_paths() {
        let base = AnalyzerOutput {
            analyzer_version: "reader".into(),
            analyzed_files: Vec::new(),
            unsupported_files: Vec::new(),
            edges: Vec::new(),
            gaps: Vec::new(),
            discovered_roots: Vec::new(),
        };
        for path in ["/src/a.ts", "src//a.ts", "src/../a.ts", "src\\a.ts", ""] {
            let root = DependencyRoot::new(path, DependencyRootKind::PackageEntry, "package.json");
            for output in [
                AnalyzerOutput {
                    analyzed_files: vec![path.into()],
                    ..base.clone()
                },
                AnalyzerOutput {
                    discovered_roots: vec![root],
                    ..base.clone()
                },
            ] {
                let error = StoredDependencyAnalysis::from_output("head", output).unwrap_err();
                assert_eq!(error, DependencyAnalysisError::InvalidPath(path.into()));
            }
        }
    }
}
