use super::{
    RETRYABLE_FAILURE, TERMINAL_FAILURE, analyzer,
    reading::Reading,
    snapshot::{DeterministicSnapshotError, NativeSource, Snapshot},
};
use crate::state::AppState;
use scope_domain::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, DependencyAnalysisError, DependencyCheckStatus,
        ViewManifestEntry, ViewManifestFile, is_analyzer_input, view_manifest_entries,
        view_manifest_hash,
    },
    dependency_graph::DependencyGraph,
    repo_config::RepoConfig,
    views::ViewId,
};
use scope_git_process::ProcessCancellation;
use scope_postgres::{
    db::{
        DependencyAnalysisClaim, DependencySnapshotFile, ViewProjectionIdentity,
        ViewProjectionWriteInput,
    },
    error::{PostgresError, PostgresErrorKind},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

#[derive(Clone)]
enum ViewOutcome {
    Analyzed(Arc<ViewAnalysis>),
    Failed { terminal: bool },
}

struct ViewAnalysis {
    graph: DependencyGraph,
    analyzed_files: BTreeSet<String>,
    unsupported: bool,
}

impl ViewAnalysis {
    fn new(graph: DependencyGraph) -> Self {
        let analyzed_files = graph
            .analyzed_files()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        Self {
            unsupported: analyzed_files.is_empty() && graph.gaps.is_empty(),
            analyzed_files,
            graph,
        }
    }
}

#[derive(Serialize)]
struct BlobExtraction {
    size_bytes: u64,
    analyzed: bool,
}

pub(crate) async fn projection_config(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
) -> anyhow::Result<Option<RepoConfig>> {
    let Some((owner, name)) = claim.incarnation.repository_id().split_once('/') else {
        anyhow::bail!("dependency analysis repository id has no owner");
    };
    let repositories = state.metadata.repositories();
    let Some(context) = repositories.repository_access(owner, name, None).await? else {
        return Ok(None);
    };
    if context.incarnation() != claim.incarnation
        || context.record.content_version != claim.content_version
    {
        return Ok(None);
    }
    Ok(Some(
        repositories
            .repository_policy_config(&context)
            .await?
            .repo_config,
    ))
}

pub(crate) async fn run_view_projections(
    state: &AppState,
    (claim, written): (&DependencyAnalysisClaim, Option<&Snapshot>),
    config: &RepoConfig,
    cancellation: &ProcessCancellation,
    now_unix: u64,
) -> anyhow::Result<()> {
    let views = config.views();
    let settled = state
        .metadata
        .jobs()
        .settled_view_projections(
            claim.incarnation.repository_id(),
            claim.incarnation.incarnation_id(),
            claim.content_version,
            &claim.head_oid,
            &extractor_versions_key(),
        )
        .await?;
    let mut outcomes = HashMap::<String, ViewOutcome>::new();
    for view in views.iter().filter(|view| !views.is_full(&view.id)) {
        if cancellation.is_cancelled() {
            anyhow::bail!("dependency view projection was canceled");
        }
        let visible = visible_files(config, &view.id, &claim.files);
        let entries = view_manifest_entries(
            config,
            &view.id,
            visible.iter().map(|file| ViewManifestFile {
                path: &file.path,
                git_oid: &file.blob.git_oid,
                git_file_mode: &file.blob.git_file_mode,
            }),
        );
        let manifest_hash = view_manifest_hash(&view.id, &entries);
        if settled.get(&view.id) == Some(&manifest_hash) {
            continue;
        }
        if let Some(analysis) = reusable_analysis(state, claim, &view.id, &manifest_hash).await? {
            save_view(
                state,
                claim,
                &view.id,
                manifest_hash,
                ViewOutcome::Analyzed(Arc::new(analysis)),
                now_unix,
            )
            .await?;
            continue;
        }
        let signature = content_signature(&entries);
        let outcome = match outcomes.get(&signature) {
            Some(outcome) => outcome.clone(),
            None => {
                let outcome = analyze_view(state, (claim, written), &visible, cancellation).await?;
                if let ViewOutcome::Analyzed(analysis) = &outcome
                    && let Err(error) =
                        record_blob_extractions(state, claim, &visible, analysis, now_unix).await
                {
                    tracing::warn!(%error, "dependency blob extraction cache update failed");
                }
                outcomes.insert(signature, outcome.clone());
                outcome
            }
        };
        save_view(state, claim, &view.id, manifest_hash, outcome, now_unix).await?;
    }
    Ok(())
}

fn extractor_versions_key() -> String {
    analyzer::active_extractor_versions().canonical_key()
}

fn visible_files(
    config: &RepoConfig,
    view: &ViewId,
    files: &[DependencySnapshotFile],
) -> Vec<DependencySnapshotFile> {
    files
        .iter()
        .filter(|file| config.view_shows_path(view, &file.path))
        .cloned()
        .collect()
}

fn relative_path(file: &DependencySnapshotFile) -> &str {
    file.path.as_str().trim_start_matches('/')
}

fn content_signature(entries: &[ViewManifestEntry<'_>]) -> String {
    let mut digest = Sha256::new();
    for entry in entries {
        for value in [entry.path, entry.git_oid, entry.git_file_mode] {
            digest.update((value.len() as u64).to_le_bytes());
            digest.update(value.as_bytes());
        }
    }
    hex::encode(digest.finalize())
}

async fn reusable_analysis(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    view_id: &ViewId,
    view_manifest_hash: &str,
) -> anyhow::Result<Option<ViewAnalysis>> {
    let graph = state
        .metadata
        .jobs()
        .reusable_view_projection(ViewProjectionIdentity {
            repo_id: claim.incarnation.repository_id(),
            incarnation_id: claim.incarnation.incarnation_id(),
            view_id,
            view_manifest_hash,
            extractor_versions_key: &extractor_versions_key(),
        })
        .await?;
    Ok(graph.map(|graph| ViewAnalysis::new(graph.at_commit(&claim.head_oid))))
}

async fn analyze_view(
    state: &AppState,
    (claim, written): (&DependencyAnalysisClaim, Option<&Snapshot>),
    visible: &[DependencySnapshotFile],
    cancellation: &ProcessCancellation,
) -> anyhow::Result<ViewOutcome> {
    let result = analyzed_graph(state, (claim, written), visible, cancellation.clone()).await;
    if cancellation.is_cancelled() {
        anyhow::bail!("dependency view projection was canceled");
    }
    Ok(match result {
        Ok(analysis) => ViewOutcome::Analyzed(Arc::new(analysis)),
        Err(error) => {
            tracing::warn!(repo_id = claim.incarnation.repository_id(), %error, "dependency view projection failed");
            ViewOutcome::Failed {
                terminal: is_terminal(&error),
            }
        }
    })
}

async fn analyzed_graph(
    state: &AppState,
    (claim, written): (&DependencyAnalysisClaim, Option<&Snapshot>),
    visible: &[DependencySnapshotFile],
    cancellation: ProcessCancellation,
) -> anyhow::Result<ViewAnalysis> {
    let reading = Reading {
        state,
        incarnation: &claim.incarnation,
        contents: (NativeSource::Published, written),
        files: visible,
        commit_oid: &claim.head_oid,
        held_while_analyzing: (),
        cancellation: &cancellation,
    };
    let (graph, _) = reading.graph().await?;
    Ok(ViewAnalysis::new(graph))
}

fn is_terminal(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<DeterministicSnapshotError>() || cause.is::<DependencyAnalysisError>()
    })
}

async fn save_view(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    view_id: &ViewId,
    view_manifest_hash: String,
    outcome: ViewOutcome,
    now_unix: u64,
) -> anyhow::Result<()> {
    let input = ViewProjectionWriteInput {
        repo_id: claim.incarnation.repository_id().to_string(),
        incarnation_id: claim.incarnation.incarnation_id().to_string(),
        repo_version: claim.content_version,
        head_oid: claim.head_oid.clone(),
        view_id: view_id.clone(),
        view_manifest_hash,
        extractor_versions_key: extractor_versions_key(),
        status: DependencyCheckStatus::Failed,
        terminal_failure: false,
        error: None,
        graph: None,
    };
    let jobs = state.metadata.jobs();
    let input = match outcome {
        ViewOutcome::Analyzed(analysis) => {
            let ready = ViewProjectionWriteInput {
                extractor_versions_key: analysis.graph.extractor_versions.canonical_key(),
                status: if analysis.unsupported {
                    DependencyCheckStatus::Unsupported
                } else {
                    DependencyCheckStatus::Ready
                },
                graph: Some(analysis.graph.clone()),
                ..input.clone()
            };
            match jobs.save_view_dependency_projection(ready, now_unix).await {
                Ok(_) => return Ok(()),
                Err(error) if is_exhausted(&error) => failed(input, true),
                Err(error) => return Err(error.into()),
            }
        }
        ViewOutcome::Failed { terminal } => failed(input, terminal),
    };
    jobs.save_view_dependency_projection(input, now_unix)
        .await?;
    Ok(())
}

fn failed(input: ViewProjectionWriteInput, terminal: bool) -> ViewProjectionWriteInput {
    ViewProjectionWriteInput {
        terminal_failure: terminal,
        error: Some(
            if terminal {
                TERMINAL_FAILURE
            } else {
                RETRYABLE_FAILURE
            }
            .to_string(),
        ),
        ..input
    }
}

fn is_exhausted(error: &PostgresError) -> bool {
    error.kind == PostgresErrorKind::ResourceExhausted
}

async fn record_blob_extractions(
    state: &AppState,
    claim: &DependencyAnalysisClaim,
    visible: &[DependencySnapshotFile],
    analysis: &ViewAnalysis,
    now_unix: u64,
) -> anyhow::Result<()> {
    let mut extractions = BTreeMap::<&str, BlobExtraction>::new();
    for file in visible
        .iter()
        .filter(|file| !file.blob.git_oid.is_empty() && is_analyzer_input(relative_path(file)))
    {
        let extraction = extractions
            .entry(file.blob.git_oid.as_str())
            .or_insert(BlobExtraction {
                size_bytes: file.blob.size_bytes,
                analyzed: false,
            });
        extraction.analyzed |= analysis.analyzed_files.contains(relative_path(file));
    }
    let oids = extractions
        .keys()
        .map(|oid| (*oid).to_string())
        .collect::<Vec<_>>();
    let repo_id = claim.incarnation.repository_id();
    let incarnation_id = claim.incarnation.incarnation_id();
    let jobs = state.metadata.jobs();
    let cached = jobs
        .load_blob_extractions(repo_id, incarnation_id, DEPENDENCY_ANALYZER_VERSION, &oids)
        .await?;
    let missing = extractions
        .into_iter()
        .filter(|(oid, _)| !cached.contains_key(*oid))
        .map(|(oid, extraction)| Ok((oid.to_string(), serde_json::to_value(extraction)?)))
        .collect::<Result<Vec<_>, serde_json::Error>>()?;
    jobs.save_blob_extractions(
        repo_id,
        incarnation_id,
        DEPENDENCY_ANALYZER_VERSION,
        &missing,
        now_unix,
    )
    .await?;
    Ok(())
}
