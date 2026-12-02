use crate::{policy::ScopePath, repo_config::RepoConfig, views::ViewId};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};
use thiserror::Error;

pub const DEPENDENCY_ANALYZER_VERSION: &str = "oxc_parser@0.155.0+oxc_resolver@11.24.3+scope-5";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AnalyzerOutput {
    pub analyzer_version: String,
    pub analyzed_files: Vec<String>,
    pub unsupported_files: Vec<String>,
    pub edges: Vec<DependencyEdge>,
    pub gaps: Vec<DependencyGap>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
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
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct DependencyFinding {
    pub source_path: String,
    pub target_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependencyReport {
    pub commit_oid: String,
    pub analyzer_version: String,
    pub analyzed_file_count: usize,
    pub unsupported_files: Vec<String>,
    pub gaps: Vec<DependencyGap>,
    pub findings: Vec<DependencyFinding>,
    pub public_file_count: usize,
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

        Ok(Self {
            commit_oid,
            analyzer_version: output.analyzer_version,
            analyzed_files,
            unsupported_files,
            edges,
            gaps,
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

pub fn evaluate_dependency_analysis(
    analysis: &StoredDependencyAnalysis,
    config: &RepoConfig,
) -> Result<DependencyReport, DependencyAnalysisError> {
    let views = config.views();
    let anyone = views.anyone().map_or(0, |anyone| views.view_mask(anyone));
    let mut labels = HashMap::<&str, ViewId>::new();
    for path in analysis
        .edges
        .iter()
        .flat_map(|edge| [edge.source_path.as_str(), edge.target_path.as_str()])
    {
        if !labels.contains_key(path) {
            labels.insert(path, config.label_for_path(&dependency_scope_path(path)?));
        }
    }
    let mut findings = BTreeSet::new();
    for edge in &analysis.edges {
        if let (Some(source), Some(target)) = (
            labels.get(edge.source_path.as_str()),
            labels.get(edge.target_path.as_str()),
        ) && views.exposed_views_mask(source, target) & anyone != 0
        {
            findings.insert(DependencyFinding {
                source_path: edge.source_path.clone(),
                target_path: edge.target_path.clone(),
            });
        }
    }
    let findings = findings.into_iter().collect::<Vec<_>>();
    let public_file_count = findings
        .iter()
        .map(|finding| finding.source_path.as_str())
        .collect::<BTreeSet<_>>()
        .len();

    Ok(DependencyReport {
        commit_oid: analysis.commit_oid.clone(),
        analyzer_version: analysis.analyzer_version.clone(),
        analyzed_file_count: analysis.analyzed_files.len(),
        unsupported_files: analysis.unsupported_files.clone(),
        gaps: analysis.gaps.clone(),
        findings,
        public_file_count,
    })
}

fn normalized_paths(paths: Vec<String>) -> Result<Vec<String>, DependencyAnalysisError> {
    let paths = paths.into_iter().collect::<BTreeSet<_>>();
    for path in &paths {
        dependency_scope_path(path)?;
    }
    Ok(paths.into_iter().collect())
}

fn dependency_scope_path(path: &str) -> Result<ScopePath, DependencyAnalysisError> {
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
    use crate::repo_config::RepoConfigFileRule;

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

    #[test]
    fn reports_only_direct_public_to_private_pairs() {
        let report = evaluate_dependency_analysis(
            &analysis(vec![
                edge("public/a.ts", "public/b.ts", DependencyEdgeKind::Import),
                edge("public/b.ts", "private/c.ts", DependencyEdgeKind::Import),
                edge("private/c.ts", "private/d.ts", DependencyEdgeKind::Import),
            ]),
            &config(),
        )
        .unwrap();

        assert_eq!(
            report.findings,
            vec![DependencyFinding {
                source_path: "public/b.ts".into(),
                target_path: "private/c.ts".into(),
            }]
        );
        assert_eq!(report.public_file_count, 1);
        assert_eq!(report.gaps[0].path, ".");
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
        assert_eq!(report.public_file_count, 1);
    }

    #[test]
    fn unsupported_means_nothing_was_analyzed_and_nothing_was_reported() {
        let output = |analyzed: Vec<String>, gaps: Vec<DependencyGap>| AnalyzerOutput {
            analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
            analyzed_files: analyzed,
            unsupported_files: vec!["src/main.rs".into()],
            edges: Vec::new(),
            gaps,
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
        for path in ["/src/a.ts", "src//a.ts", "src/../a.ts", "src\\a.ts", ""] {
            let error = StoredDependencyAnalysis::from_output(
                "head",
                AnalyzerOutput {
                    analyzer_version: "reader".into(),
                    analyzed_files: vec![path.into()],
                    unsupported_files: Vec::new(),
                    edges: Vec::new(),
                    gaps: Vec::new(),
                },
            )
            .unwrap_err();
            assert_eq!(error, DependencyAnalysisError::InvalidPath(path.into()));
        }
    }
}
