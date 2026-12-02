mod objects;
mod refs;
mod requests;

use crate::{
    error::ApiError,
    git::{
        blocking,
        cache::GitRepoHandle,
        command::{git_main_oid, run_git},
        repository_git::RepositoryGit,
        request_refs::request_view_bases,
        staging::add_receive_pack_alternate,
    },
    persistence::unix_now,
    state::AppState,
};
use scope_domain::{
    requests::{GitFetchAsk, canonical_request_ref},
    views::ViewId,
};
use scope_postgres::db::GitFetchReader;

pub(crate) async fn prepare(
    state: &AppState,
    read: super::AuthorizedGitRead,
    view: &ViewId,
    ask: &GitFetchAsk,
) -> Result<FetchFolder, ApiError> {
    let super::AuthorizedGitRead {
        source,
        viewer_user_id,
    } = read;
    let config = source.repo_config.clone();
    let access = source.context.access.clone();
    let views = source.context.views.clone();
    let git = RepositoryGit::of_read_source(source);
    let reader = GitFetchReader {
        repo_id: git.incarnation.repository_id(),
        visibility_fingerprint: &scope_domain::repo_config::repo_config_fingerprint(&config)
            .map_err(ApiError::internal)?,
        view,
        user_id: viewer_user_id.as_deref(),
    };
    let mut selection = requests::readable_requests(state, &reader, &access, &views, ask).await?;
    let full = view == views.full();
    let unprepared = requests::split_unprepared(state, &reader, ask, full, &mut selection).await?;
    let base = match git.git_head.as_ref() {
        Some(head) if full => {
            state
                .repository_engine
                .materialize_repository(state, &git.incarnation, head)
                .await?
        }
        _ => git.view_repo(state, &views, view).await?,
    };
    let main_oid = {
        let base = base.share()?;
        blocking::run(move || git_main_oid(&base, "reading fetch main")).await?
    };
    let bases = request_view_bases(state, &git, &views, &selection.requests, view).await?;
    let folder = new_folder(state, vec![base.share()?]).await?;
    let objects = objects::install_objects(
        state,
        &git,
        &config,
        &reader,
        &base,
        &selection.requests,
        &folder,
    )
    .await?;
    {
        let folder = folder.share()?;
        let alternates = objects.alternates;
        blocking::run(move || {
            for alternate in alternates {
                add_receive_pack_alternate(&folder, &alternate.join("objects"))?;
            }
            Ok(())
        })
        .await?;
    }
    let folder = objects
        .leases
        .into_iter()
        .fold(folder, GitRepoHandle::with_dependency);
    let mut attached = refs::attach_refs(&folder, selection, bases, &main_oid).await?;
    let unprepared_refs = unprepared
        .iter()
        .filter_map(|request| request.change.as_ref())
        .map(|change| {
            (
                canonical_request_ref(&change.branch_name),
                change.head_oid.clone(),
            )
        })
        .collect();
    attached.extend(unprepared);
    if ask.is_listing() {
        state
            .metadata
            .repositories()
            .record_git_fetch_advertisement(&reader, &main_oid, &attached, unix_now()?)
            .await?;
    }
    Ok(FetchFolder {
        repo: folder,
        unprepared_refs,
    })
}

pub(crate) struct FetchFolder {
    pub(crate) repo: GitRepoHandle,
    pub(crate) unprepared_refs: Vec<(String, String)>,
}

async fn new_folder(
    state: &AppState,
    dependencies: Vec<GitRepoHandle>,
) -> Result<GitRepoHandle, ApiError> {
    let directory = tempfile::Builder::new()
        .prefix("fetch-")
        .tempdir_in(state.repository_engine.cache_root())
        .map_err(ApiError::internal)?;
    let folder = GitRepoHandle::temporary(directory, dependencies)?;
    let path = folder.share()?;
    blocking::run(move || {
        run_git(
            None,
            &[
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                path.to_str()
                    .ok_or_else(|| ApiError::internal_message("invalid fetch path"))?,
            ],
            "initializing fetch folder",
        )
    })
    .await?;
    Ok(folder)
}
