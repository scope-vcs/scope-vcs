use crate::{error::ApiError, state::AppState};
use scope_domain::{
    policy::ScopePath,
    repository::access::RepositoryAccessContext,
    requests::{DiffStat, RevisionDiffStat},
};
use std::collections::BTreeMap;

#[tracing::instrument(skip_all)]
pub(crate) async fn readable_request_diff_stats(
    state: &AppState,
    repository: &RepositoryAccessContext,
    request_ids: &[String],
) -> Result<BTreeMap<String, DiffStat>, ApiError> {
    let requests = state.metadata.requests();
    if repository.access.reads_full_view(&repository.views) {
        return Ok(requests.current_request_diff_totals(request_ids).await?);
    }
    let recorded = requests.current_request_diff_stats(request_ids).await?;
    if recorded.is_empty() {
        return Ok(BTreeMap::new());
    }
    let repositories = state.metadata.repositories();
    let read_policy = repositories.repository_policy_config(repository).await?;
    let reader = repository.access.required_reader_view()?;
    let config = &read_policy.repo_config;
    Ok(readable(recorded, |path| {
        repository
            .views
            .shows(reader, path, &config.label_for_path(path))
    }))
}

fn readable(
    recorded: BTreeMap<String, RevisionDiffStat>,
    can_read: impl Fn(&ScopePath) -> bool,
) -> BTreeMap<String, DiffStat> {
    recorded
        .into_iter()
        .filter_map(|(request_id, stat)| Some((request_id, stat.readable_by(&can_read)?)))
        .collect()
}
