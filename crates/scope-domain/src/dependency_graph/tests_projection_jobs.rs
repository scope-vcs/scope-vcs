use super::{
    tests_projection::{config, graph, view},
    *,
};
use crate::dependency_analysis::DependencyCheckStatus;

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
