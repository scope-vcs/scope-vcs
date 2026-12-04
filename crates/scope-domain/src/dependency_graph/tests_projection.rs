use super::*;
use crate::{
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, DependencyAnalysisError, DependencyCheckStatus,
    },
    repo_config::RepoConfig,
    views::ViewId,
};
use DependencyEdgeKind::{Import, TypeImport};
use DependencyEdgePrecision::{Confirmed, Heuristic};

fn config() -> RepoConfig {
    RepoConfig::parse_json(
        br#"{
            "kind": "scope.repo-config",
            "version": 4,
            "views": [
                {"id":"maintainer","name":"Maintainers","includes":"all","readers":"assigned"},
                {"id":"public","name":"Public","includes":[],"readers":"anyone"},
                {"id":"partners","name":"Partners","includes":["public"],"readers":"assigned"}
            ],
            "files": {
                "default": "public",
                "rules": [
                    {"path":"/internal/**","view":"maintainer"},
                    {"path":"/partners/**","view":"partners"}
                ]
            }
        }"#,
    )
    .unwrap()
}

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn graph(edges: &[(&str, &str, DependencyEdgeKind, DependencyEdgePrecision)]) -> DependencyGraph {
    DependencyGraph::from_parts(
        "head",
        ExtractorVersions::js_ts_default(),
        Vec::new(),
        edges
            .iter()
            .map(
                |(source, target, kind, precision)| DependencyGraphEdgeInput {
                    source_kind: DependencyNodeKind::File,
                    source_key: (*source).into(),
                    target_kind: DependencyNodeKind::File,
                    target_key: (*target).into(),
                    kind: *kind,
                    precision: *precision,
                },
            )
            .collect(),
        Vec::new(),
    )
}

fn divergence(
    view_id: &str,
    source: &str,
    full: Option<&str>,
    projected: Option<&str>,
    kind: DependencyEdgeKind,
) -> DivergentResolution {
    DivergentResolution {
        view_id: view(view_id),
        source_path: source.into(),
        full_target: full.map(String::from),
        projected_target: projected.map(String::from),
        edge_kind: kind,
    }
}

#[test]
fn an_identical_projection_has_no_divergent_resolutions() {
    let edges = [
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
        (".scope/RULES.md", "src/app.ts", Import, Confirmed),
    ];
    let full = graph(&edges);
    let projected = graph(&[
        edges[0],
        edges[1],
        edges[2],
        ("src/app.ts", "src/guess.ts", Import, Heuristic),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        []
    );
}

#[test]
fn an_alias_that_only_resolves_through_a_hidden_config_breaks_in_the_narrower_view() {
    let full = graph(&[
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        (
            "internal/tsconfig.json",
            "src/lib/util.ts",
            Import,
            Confirmed,
        ),
        (".scope/RULES.md", "src/app.ts", Import, Confirmed),
    ]);
    let projected = graph(&[]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        [
            divergence(
                "public",
                ".scope/RULES.md",
                Some("src/app.ts"),
                None,
                Import
            ),
            divergence(
                "public",
                "src/app.ts",
                Some("src/lib/util.ts"),
                None,
                Import
            ),
        ]
    );
}

#[test]
fn an_import_that_resolves_to_a_different_visible_file_is_redirected() {
    let full = graph(&[
        ("src/app.ts", "src/lib/util.ts", Import, Confirmed),
        ("src/app.ts", "src/lib/util.ts", TypeImport, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    let projected = graph(&[
        ("src/app.ts", "src/vendor/util.ts", Import, Confirmed),
        ("src/app.ts", "src/lib/util.ts", TypeImport, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
        ("src/other.ts", "src/types.ts", Import, Confirmed),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("partners")).unwrap(),
        [
            divergence(
                "partners",
                "src/app.ts",
                Some("src/lib/util.ts"),
                Some("src/vendor/util.ts"),
                Import,
            ),
            divergence(
                "partners",
                "src/other.ts",
                None,
                Some("src/types.ts"),
                Import
            ),
        ]
    );
}

#[test]
fn several_changed_imports_from_one_source_are_reported_without_invented_pairings() {
    let full = graph(&[
        ("src/app.ts", "src/a/one.ts", Import, Confirmed),
        ("src/app.ts", "src/a/two.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    let projected = graph(&[
        ("src/app.ts", "src/b/one.ts", Import, Confirmed),
        ("src/app.ts", "src/b/two.ts", Import, Confirmed),
        ("src/app.ts", "src/types.ts", TypeImport, Confirmed),
    ]);
    assert_eq!(
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap(),
        [
            divergence("public", "src/app.ts", None, Some("src/b/one.ts"), Import),
            divergence("public", "src/app.ts", None, Some("src/b/two.ts"), Import),
            divergence("public", "src/app.ts", Some("src/a/one.ts"), None, Import),
            divergence("public", "src/app.ts", Some("src/a/two.ts"), None, Import),
        ]
    );
}

#[test]
fn projections_are_compared_only_against_a_full_graph_of_the_same_commit() {
    let full = graph(&[("src/app.ts", "src/lib/util.ts", Import, Confirmed)]);
    let projected = graph(&[]);
    let mut older = graph(&[]);
    older.commit_oid = "previous".into();
    let compare = |full: Option<&DependencyGraph>, projected: Option<&DependencyGraph>| {
        compare_matching_view_projection(full, projected, &config(), &view("public")).unwrap()
    };
    assert_eq!(
        compare(Some(&full), Some(&projected)),
        Some(vec![divergence(
            "public",
            "src/app.ts",
            Some("src/lib/util.ts"),
            None,
            Import
        )])
    );
    assert_eq!(compare(Some(&full), Some(&older)), None);
    assert_eq!(compare(None, Some(&projected)), None);
    assert_eq!(compare(Some(&full), None), None);
}

#[test]
fn a_hidden_target_is_a_view_crossing_and_never_named_as_a_divergence() {
    let full = graph(&[
        ("src/app.ts", "internal/secret.ts", Import, Confirmed),
        ("src/app.ts", "partners/deal.ts", Import, Confirmed),
        ("internal/tool.ts", "src/app.ts", Import, Confirmed),
    ]);
    let projected = graph(&[("src/app.ts", "src/secret.js", Import, Confirmed)]);
    let divergences =
        compare_view_projection(&full, &projected, &config(), &view("public")).unwrap();
    assert_eq!(
        divergences,
        [divergence(
            "public",
            "src/app.ts",
            None,
            Some("src/secret.js"),
            Import
        )]
    );
    assert_eq!(
        compare_view_projection(&full, &graph(&[]), &config(), &view("partners")).unwrap(),
        [divergence(
            "partners",
            "src/app.ts",
            Some("partners/deal.ts"),
            None,
            Import
        )]
    );
}

#[test]
fn comparing_against_an_unknown_view_is_rejected() {
    let full = graph(&[]);
    assert_eq!(
        compare_view_projection(&full, &full, &config(), &view("auditors")),
        Err(DependencyAnalysisError::UnknownView(view("auditors")))
    );
}

#[test]
fn blob_extraction_entries_are_keyed_only_by_content_and_extractor() {
    let entry = BlobExtractionEntry {
        blob_oid: "b".repeat(40),
        extractor_version: DEPENDENCY_ANALYZER_VERSION.into(),
        payload: serde_json::json!({"imports": ["./util"]}),
    };
    let encoded = serde_json::to_value(&entry).unwrap();
    assert_eq!(
        encoded
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["blob_oid", "extractor_version", "payload"]
    );
    assert_eq!(
        serde_json::from_value::<BlobExtractionEntry>(encoded).unwrap(),
        entry
    );
}

fn identity() -> ViewProjectionGraphIdentity<'static> {
    ViewProjectionGraphIdentity {
        head_oid: "head",
        extractor_versions_key: "js-ts=1",
    }
}

fn identity_of(graph: &DependencyGraph) -> (String, String) {
    (
        graph.commit_oid.clone(),
        graph.extractor_versions.canonical_key(),
    )
}

fn outcome<'a>(
    status: DependencyCheckStatus,
    terminal_failure: bool,
    error: Option<&'a str>,
    graph: Option<&'a DependencyGraph>,
) -> ViewProjectionOutcome<'a> {
    ViewProjectionOutcome {
        status,
        terminal_failure,
        error,
        graph,
    }
}

fn validate(
    outcome: ViewProjectionOutcome<'_>,
) -> Result<ValidatedViewProjectionWrite, ViewProjectionError> {
    let (head_oid, extractor_versions_key) = outcome
        .graph
        .map(identity_of)
        .unwrap_or_else(|| ("head".into(), "js-ts=1".into()));
    ValidatedViewProjectionWrite::validate(
        outcome,
        ViewProjectionGraphIdentity {
            head_oid: &head_oid,
            extractor_versions_key: &extractor_versions_key,
        },
    )
}

#[test]
fn each_reported_status_maps_to_one_stored_job_state() {
    use DependencyCheckStatus::{Failed, Pending, Ready, Unsupported, Updating};
    use ViewProjectionJobState as State;
    for (status, terminal, expected) in [
        (Pending, false, Ok(State::Pending)),
        (Updating, false, Ok(State::Pending)),
        (Ready, false, Ok(State::Ready)),
        (Unsupported, false, Ok(State::Unsupported)),
        (Failed, false, Ok(State::Failed)),
        (Failed, true, Ok(State::TerminalFailure)),
        (
            Pending,
            true,
            Err(ViewProjectionError::TerminalFailureWithoutFailure),
        ),
        (
            Updating,
            true,
            Err(ViewProjectionError::TerminalFailureWithoutFailure),
        ),
        (
            Ready,
            true,
            Err(ViewProjectionError::TerminalFailureWithoutFailure),
        ),
        (
            Unsupported,
            true,
            Err(ViewProjectionError::TerminalFailureWithoutFailure),
        ),
    ] {
        assert_eq!(State::from_outcome(status, terminal), expected);
    }
}

#[test]
fn stored_job_states_round_trip_and_unknown_states_are_rejected() {
    use ViewProjectionJobState as State;
    for state in [
        State::Pending,
        State::Ready,
        State::Failed,
        State::TerminalFailure,
        State::Unsupported,
    ] {
        assert_eq!(State::parse(state.as_str()), Ok(state));
    }
    assert_eq!(
        State::parse("running"),
        Err(ViewProjectionError::UnknownJobState("running".into()))
    );
    assert!(State::Failed.is_failure() && State::TerminalFailure.is_failure());
    assert!(!State::Pending.is_failure() && !State::Ready.is_failure());
    assert!(!State::Unsupported.is_failure());
    assert!(State::Ready.is_settled() && State::Unsupported.is_settled());
    assert!(State::TerminalFailure.is_settled());
    assert!(!State::Pending.is_settled() && !State::Failed.is_settled());
}

#[test]
fn a_ready_projection_must_carry_a_graph() {
    let graph = graph(&[]);
    assert_eq!(
        validate(outcome(DependencyCheckStatus::Ready, false, None, None)),
        Err(ViewProjectionError::ReadyWithoutGraph)
    );
    let write = validate(outcome(
        DependencyCheckStatus::Ready,
        false,
        None,
        Some(&graph),
    ))
    .unwrap();
    assert_eq!(write.state(), ViewProjectionJobState::Ready);
    assert_eq!(write.error(), None);
}

#[test]
fn a_failed_projection_cannot_carry_a_graph() {
    let graph = graph(&[]);
    for terminal in [false, true] {
        assert_eq!(
            validate(outcome(
                DependencyCheckStatus::Failed,
                terminal,
                Some("boom"),
                Some(&graph)
            )),
            Err(ViewProjectionError::FailureWithGraph)
        );
    }
}

#[test]
fn only_a_failed_projection_can_carry_an_error() {
    let graph = graph(&[]);
    for (status, graph) in [
        (DependencyCheckStatus::Pending, None),
        (DependencyCheckStatus::Updating, None),
        (DependencyCheckStatus::Unsupported, None),
        (DependencyCheckStatus::Ready, Some(&graph)),
    ] {
        assert_eq!(
            validate(outcome(status, false, Some("boom"), graph)),
            Err(ViewProjectionError::ErrorWithoutFailure)
        );
    }
}

#[test]
fn unfinished_and_unsupported_projections_may_retain_a_graph() {
    let graph = graph(&[]);
    for (status, state) in [
        (
            DependencyCheckStatus::Pending,
            ViewProjectionJobState::Pending,
        ),
        (
            DependencyCheckStatus::Unsupported,
            ViewProjectionJobState::Unsupported,
        ),
    ] {
        for graph in [None, Some(&graph)] {
            let write = validate(outcome(status, false, None, graph)).unwrap();
            assert_eq!((write.state(), write.error()), (state, None));
        }
    }
}

#[test]
fn a_failure_error_is_trimmed_capped_and_never_empty() {
    let long = format!("  {}  ", "x".repeat(MAX_DEPENDENCY_ERROR_CHARS + 50));
    let write = validate(outcome(
        DependencyCheckStatus::Failed,
        false,
        Some(&long),
        None,
    ))
    .unwrap();
    assert_eq!(write.state(), ViewProjectionJobState::Failed);
    assert_eq!(
        write.error(),
        Some("x".repeat(MAX_DEPENDENCY_ERROR_CHARS).as_str())
    );
    for error in [None, Some("   ")] {
        let write = validate(outcome(DependencyCheckStatus::Failed, true, error, None)).unwrap();
        assert_eq!(write.state(), ViewProjectionJobState::TerminalFailure);
        assert_eq!(
            write.error(),
            Some("dependency analysis failed without a diagnostic")
        );
    }
    assert_eq!(bounded_dependency_error(" kept "), "kept");
}

#[test]
fn a_graph_must_match_the_projection_commit_and_extractor_versions() {
    let graph = graph(&[]);
    let (head_oid, extractor_versions_key) = identity_of(&graph);
    for identity in [
        ViewProjectionGraphIdentity {
            head_oid: "other-head",
            extractor_versions_key: &extractor_versions_key,
        },
        ViewProjectionGraphIdentity {
            head_oid: &head_oid,
            extractor_versions_key: "js-ts=0",
        },
    ] {
        assert_eq!(
            ValidatedViewProjectionWrite::validate(
                outcome(DependencyCheckStatus::Ready, false, None, Some(&graph)),
                identity,
            ),
            Err(ViewProjectionError::GraphIdentityMismatch)
        );
    }
    assert_eq!(
        ValidatedViewProjectionWrite::validate(
            outcome(DependencyCheckStatus::Pending, false, None, None),
            identity(),
        )
        .map(|write| write.state()),
        Ok(ViewProjectionJobState::Pending)
    );
}

#[test]
fn the_full_view_is_never_a_projection_target() {
    let config = config();
    let full = config.views().full().clone();
    for current in [true, false] {
        assert_eq!(
            view_projection_target(config.views(), &full, current),
            Err(ViewProjectionError::FullViewTarget)
        );
    }
}

#[test]
fn a_projection_write_targets_only_a_configured_view_at_the_current_revision() {
    let config = config();
    let views = config.views();
    assert_eq!(
        view_projection_target(views, &view("public"), true),
        Ok(ViewProjectionTarget::Current)
    );
    assert_eq!(
        view_projection_target(views, &view("public"), false),
        Ok(ViewProjectionTarget::Stale)
    );
    assert_eq!(
        view_projection_target(views, &view("auditors"), true),
        Ok(ViewProjectionTarget::Stale)
    );
}

fn job(state: ViewProjectionJobState, revision_is_current: bool) -> ViewProjectionJob<'static> {
    ViewProjectionJob {
        state,
        revision_is_current,
        view_manifest_hash: "manifest",
        head_oid: "head",
        last_error: Some("stored error"),
    }
}

const RETAINED: RetainedViewGraph<'static> = RetainedViewGraph {
    view_manifest_hash: "manifest",
    head_oid: "head",
};

fn resolved(status: DependencyCheckStatus, error: Option<&str>) -> ResolvedViewProjectionStatus {
    ResolvedViewProjectionStatus {
        status,
        error: error.map(String::from),
    }
}

#[test]
fn a_projection_without_a_current_job_waits_on_its_retained_graph() {
    use DependencyCheckStatus::{Pending, Updating};
    use ViewProjectionJobState as State;
    assert_eq!(
        resolve_view_projection_status(None, None),
        resolved(Pending, None)
    );
    assert_eq!(
        resolve_view_projection_status(None, Some(RETAINED)),
        resolved(Updating, None)
    );
    for state in [
        State::Pending,
        State::Ready,
        State::Failed,
        State::TerminalFailure,
        State::Unsupported,
    ] {
        assert_eq!(
            resolve_view_projection_status(Some(job(state, false)), None),
            resolved(Pending, None)
        );
        assert_eq!(
            resolve_view_projection_status(Some(job(state, false)), Some(RETAINED)),
            resolved(Updating, None)
        );
    }
}

#[test]
fn a_current_failed_job_reports_its_stored_error_even_with_a_retained_graph() {
    for state in [
        ViewProjectionJobState::Failed,
        ViewProjectionJobState::TerminalFailure,
    ] {
        for retained in [None, Some(RETAINED)] {
            assert_eq!(
                resolve_view_projection_status(Some(job(state, true)), retained),
                resolved(DependencyCheckStatus::Failed, Some("stored error"))
            );
        }
    }
}

#[test]
fn a_current_unsupported_job_is_unsupported_regardless_of_retained_graphs() {
    for retained in [None, Some(RETAINED)] {
        assert_eq!(
            resolve_view_projection_status(
                Some(job(ViewProjectionJobState::Unsupported, true)),
                retained
            ),
            resolved(DependencyCheckStatus::Unsupported, None)
        );
    }
}

#[test]
fn a_current_ready_job_is_ready_only_with_its_own_graph() {
    use DependencyCheckStatus::{Pending, Ready, Updating};
    let ready = Some(job(ViewProjectionJobState::Ready, true));
    assert_eq!(
        resolve_view_projection_status(ready, Some(RETAINED)),
        resolved(Ready, None)
    );
    assert_eq!(
        resolve_view_projection_status(ready, None),
        resolved(Pending, None)
    );
    for retained in [
        RetainedViewGraph {
            view_manifest_hash: "older-manifest",
            head_oid: "head",
        },
        RetainedViewGraph {
            view_manifest_hash: "manifest",
            head_oid: "older-head",
        },
    ] {
        assert_eq!(
            resolve_view_projection_status(ready, Some(retained)),
            resolved(Updating, None)
        );
    }
}

#[test]
fn a_current_pending_job_keeps_waiting() {
    use DependencyCheckStatus::{Pending, Updating};
    let pending = Some(job(ViewProjectionJobState::Pending, true));
    assert_eq!(
        resolve_view_projection_status(pending, None),
        resolved(Pending, None)
    );
    assert_eq!(
        resolve_view_projection_status(pending, Some(RETAINED)),
        resolved(Updating, None)
    );
}
