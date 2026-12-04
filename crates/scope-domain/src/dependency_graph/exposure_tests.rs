use super::*;
use crate::dependency_analysis::DependencyCheckStatus;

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

fn exposed(
    status: DependencyCheckStatus,
    error: Option<&str>,
    exposes_retained_graph: bool,
) -> ExposedViewProjection {
    ExposedViewProjection {
        status,
        error: error.map(String::from),
        exposes_retained_graph,
    }
}

#[test]
fn a_retained_graph_is_exposed_only_while_it_matches_the_current_view_manifest() {
    use DependencyCheckStatus::{Failed, Pending, Ready, Unsupported};
    use ViewProjectionJobState as State;
    for revision_is_current in [true, false] {
        let ready = Some(job(State::Ready, revision_is_current));
        assert_eq!(
            resolve_exposed_view_projection(ready, Some(RETAINED), "manifest"),
            exposed(Ready, None, true)
        );
        assert_eq!(
            resolve_exposed_view_projection(ready, Some(RETAINED), "narrowed"),
            exposed(Pending, None, false)
        );
        for state in [State::Failed, State::TerminalFailure] {
            let failed = Some(job(state, revision_is_current));
            assert_eq!(
                resolve_exposed_view_projection(failed, Some(RETAINED), "manifest"),
                exposed(Failed, Some("stored error"), true)
            );
            assert_eq!(
                resolve_exposed_view_projection(failed, Some(RETAINED), "narrowed"),
                exposed(Pending, None, false)
            );
        }
        let unsupported = Some(job(State::Unsupported, revision_is_current));
        assert_eq!(
            resolve_exposed_view_projection(unsupported, None, "manifest"),
            exposed(Unsupported, None, false)
        );
    }
    assert_eq!(
        resolve_exposed_view_projection(None, Some(RETAINED), "narrowed"),
        exposed(Pending, None, false)
    );
    let narrowed_job = ViewProjectionJob {
        view_manifest_hash: "narrowed",
        ..job(State::Failed, true)
    };
    assert_eq!(
        resolve_exposed_view_projection(Some(narrowed_job), Some(RETAINED), "narrowed"),
        exposed(Failed, Some("stored error"), false)
    );
}

#[test]
fn missing_loaded_graphs_downgrade_ready_and_updating_projections_to_pending() {
    use DependencyCheckStatus::{Failed, Pending, Ready, Unsupported, Updating};
    for (status, expected_without_graph) in [
        (Ready, Pending),
        (Updating, Pending),
        (Pending, Pending),
        (Failed, Failed),
        (Unsupported, Unsupported),
    ] {
        assert_eq!(
            resolve_loaded_view_projection_status(status, false),
            expected_without_graph
        );
        assert_eq!(resolve_loaded_view_projection_status(status, true), status);
    }
}
