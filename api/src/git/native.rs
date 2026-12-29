use super::{
    ReceivePackBody, ReceivePackProbe, answer_receive_pack_probe,
    native_push::{self, GitReport, RefUpdate, SavedPush},
    spawn_git_work,
};
use crate::{
    config::MAX_RECEIVE_PACK_BYTES,
    downloads::Download,
    error::ApiError,
    git::{
        command::git_is_ancestor,
        fetch_timing::{self, Phase},
        github_main::GitHubMainRepo,
        http_backend::{
            ReceivePackRun, ReceivedPack, git_receive_pack_advertisement, receive_pack,
            receive_pack_listing,
        },
        run_blocking,
        upload::{
            AuthorizedGitRead, GitProtocol, git_advertisement_error, git_response,
            git_upload_pack_advertisement, git_upload_pack_error, partial_history_notice,
            reachable_upload_pack_response, skipped_refs_notice,
        },
    },
    runtime_budgets::RuntimePermit,
    state::AppState,
    use_cases::request_base_publication::RequestBasePublicationHeaders,
    vcs::git_bridge::{
        self, DirectPush, ExportedRepo, GitAnswer, GitRead, MAIN_GIT_REF, NativeGitPusher,
        NativeGitReader, PushListing, PushedCommit, PushedTree, REQUEST_GIT_REF_PREFIX,
        RequestPush, RequestRefs,
    },
};
use axum::{body::Body, extract::Request, response::Response};
use scope_domain::{requests::RequestBase, views::ViewId};
use scope_postgres::db::NativeGitCommit;

const TOO_LARGE_TO_UNPACK: &str = "a file in this push unpacks to more than 512 MiB; take it out of every commit you push, then push again";
const OUT_OF_MEMORY: &str = "out of memory";
const TOO_MUCH_TO_UNPACK: &str = "this push takes too much memory to unpack; push fewer commits at a time, or take very large files out of every commit, then push again";
const UPLOAD_RESULT: &str = "application/x-git-upload-pack-result";
const RECEIVE_REQUEST: &str = "application/x-git-receive-pack-request";
const RECEIVE_RESULT: &str = "application/x-git-receive-pack-result";
const RECEIVE_ADVERTISEMENT: &str = "application/x-git-receive-pack-advertisement";

async fn admitted(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
) -> Result<(RuntimePermit, NativeGitReader), ApiError> {
    fetch_timing::phase(Phase::Admission);
    let permit = state.runtime_budgets.admit_native_vcs_read().await?;
    fetch_timing::phase(Phase::Request);
    let reader = NativeGitReader::new(read.source, read.viewer_user_id, view);
    Ok((permit, reader))
}

pub(super) async fn upload_advertisement(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
    protocol: GitProtocol,
    permit: RuntimePermit,
) -> Response {
    let refs = match protocol {
        GitProtocol::V2 => RequestRefs::Skip,
        GitProtocol::V0 => RequestRefs::Every,
    };
    let exported = async {
        let (_permit, reader) = admitted(state, read, view).await?;
        git_bridge::export_for_read(state, &reader, GitRead::List(refs, None)).await
    };
    let exported = match exported.await {
        Ok(exported) => exported,
        Err(error) => return git_advertisement_error(error.into_public_message()),
    };
    let timeout = state.runtime_budgets.git_command_timeout();
    run_blocking(move || {
        let _permit = permit;
        Ok(git_upload_pack_advertisement(
            exported.as_ref(),
            protocol,
            timeout,
        ))
    })
    .await
    .unwrap_or_else(|error| git_advertisement_error(error.into_public_message()))
}

pub(super) async fn upload_pack(
    state: &AppState,
    read: AuthorizedGitRead,
    view: &ViewId,
    (body, protocol): (Vec<u8>, GitProtocol),
    (permit, download): (RuntimePermit, Download),
) -> Response {
    let wanted = match protocol.upload_pack_request(&body) {
        Ok(wanted) => wanted,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let reach = wanted.reach();
    let answer = async {
        let (_permit, reader) = admitted(state, read, view).await?;
        git_bridge::answer_read(state, &reader, wanted).await
    };
    let exported = match answer.await {
        Ok(GitAnswer::Exported(exported)) => exported,
        Ok(GitAnswer::Listed(shown, refs)) => {
            return git_response(UPLOAD_RESULT, shown.body(&refs));
        }
        Ok(GitAnswer::Sent(plain, pack)) => return git_response(UPLOAD_RESULT, plain.body(&pack)),
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let timeout = state.runtime_budgets.git_command_timeout();
    let checked = run_blocking(move || {
        let skipped = skipped_refs_notice(&exported, &body, timeout);
        Ok((exported, body, skipped, permit, download))
    });
    let (exported, body, skipped, permit, download) = match checked.await {
        Ok(checked) => checked,
        Err(error) => return git_upload_pack_error(error.into_public_message()),
    };
    let skipped = skipped.unwrap_or_else(|error| {
        tracing::warn!(?error, "could not tell which refs Git will leave out");
        None
    });
    let notice = partial_history_notice(reach)
        .filter(|_| exported.lacks_older_commits)
        .or(skipped);
    let serving = (permit, download, state.data_dir.as_path());
    reachable_upload_pack_response(exported, (body, notice), protocol, serving)
        .unwrap_or_else(|error| git_upload_pack_error(error.into_public_message()))
}

pub(super) async fn receive_advertisement(state: AppState, pusher: NativeGitPusher) -> Response {
    let work = async move {
        fetch_timing::phase(Phase::Admission);
        let receive = state.runtime_budgets.admit_receive_pack().await?;
        let read = state.runtime_budgets.admit_native_vcs_read().await?;
        let exported = match git_bridge::list_for_push(&state, &pusher).await? {
            PushListing::Exported(exported) => exported,
            PushListing::Current { refs, shallow } => {
                fetch_timing::phase(Phase::ReceivePack);
                return run_blocking(move || {
                    let _permits = (receive, read);
                    let body = receive_pack_listing(&refs, shallow.as_deref())?;
                    Ok(git_response(RECEIVE_ADVERTISEMENT, body))
                })
                .await;
            }
        };
        let remote_user = pusher.user_id().to_string();
        fetch_timing::phase(Phase::ReceivePack);
        run_blocking(move || {
            let _permits = (receive, read);
            let cgi = git_receive_pack_advertisement((*exported).as_ref(), &remote_user)?;
            Ok(cgi.into_response())
        })
        .await
    };
    spawn_git_work(work, "Git receive advertisement failed").await
}

pub(super) async fn receive(
    state: AppState,
    pusher: NativeGitPusher,
    request: Request,
) -> Response {
    let deadline = state.runtime_budgets.git_command_timeout();
    let request = match answer_receive_pack_probe(request, deadline).await {
        ReceivePackProbe::Answered(response) => return response,
        ReceivePackProbe::Upload(request) => request,
    };
    let work = async move { receive_push(&state, &pusher, request).await };
    spawn_git_work(work, "Git receive operation failed").await
}

async fn receive_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    request: Request,
) -> Result<Response, ApiError> {
    fetch_timing::phase(Phase::Admission);
    let _push = state
        .runtime_budgets
        .admit_push(pusher.repo_id(), pusher.user_id())
        .await?;
    let _receive = state.runtime_budgets.admit_receive_pack().await?;
    fetch_timing::phase(Phase::Request);
    let selection = RequestBasePublicationHeaders::parse(request.headers())?;
    let input = ReceivePackBody::of(request)?;
    let timeout = state.runtime_budgets.git_command_timeout();
    let mut commands = native_push::read_push_commands(input.body, timeout).await?;
    if commands.updates.is_empty() {
        return Ok(git_response(RECEIVE_RESULT, Vec::new()));
    }
    let content_length = commands.content_length(input.content_length);
    if input.content_type.as_deref() == Some(RECEIVE_REQUEST)
        && let clock = state.runtime_budgets.git_transfer_limits().start()
        && let Some((refname, sent)) = commands.small_push(content_length, clock).await?
    {
        fetch_timing::phase(Phase::Inspect);
        let named = (refname.as_str(), selection.as_ref());
        if let Some(push) = git_bridge::read_push(state, pusher, named, sent).await {
            fetch_timing::path("direct");
            fetch_timing::phase(Phase::Metadata);
            let saved = match push {
                DirectPush::Main(heads, change) => {
                    git_bridge::push_main(state, pusher, &heads, (change, None)).await
                }
                DirectPush::Request(push, tree) => {
                    let tree = std::future::ready(Ok(tree));
                    save_request(state, pusher, (*push, tree), selection.as_ref()).await
                }
            };
            let statuses = [(refname, saved.map_err(ApiError::into_public_message))];
            let report = native_push::report_body(commands.client, "ok", &statuses);
            return Ok(git_response(RECEIVE_RESULT, report));
        }
    }
    let refs = RequestRefs::pushed(
        commands
            .updates
            .iter()
            .map(|update| update.refname.as_str()),
    )
    .including_selected(state, pusher, selection.as_ref())
    .await?;
    let accepts_shallow = pusher.awaits_first_push() && commands.only_creates(MAIN_GIT_REF);
    let unpack = async |refs: &RequestRefs, body: Body, one_thread: bool| {
        let wanted = (refs, Some(commands.haves.as_slice()));
        let exported = git_bridge::export_for_push(state, pusher, wanted).await?;
        fetch_timing::phase(Phase::ReceivePack);
        let run = ReceivePackRun {
            staging_repo: exported.as_ref(),
            content_length,
            max_bytes: MAX_RECEIVE_PACK_BYTES,
            content_type: input.content_type.clone(),
            remote_user: pusher.user_id(),
            accepts_shallow,
            one_thread,
        };
        let unpacked = match receive_pack(state, run, body).await? {
            ReceivedPack::Abandoned => Ok(GitReport::abandoned("Git could not read the upload")),
            ReceivedPack::OutOfMemory => Ok(GitReport::abandoned(OUT_OF_MEMORY)),
            ReceivedPack::TooLarge => Ok(refused(&commands.updates, TOO_LARGE_TO_UNPACK)),
            ReceivedPack::StagingLimit => Ok(refused(
                &commands.updates,
                "this push exceeds the temporary pack size limit; push fewer commits at a time",
            )),
            ReceivedPack::Answered(cgi) if !cgi.status.is_success() => Err(cgi.into_response()),
            ReceivedPack::Answered(cgi) => {
                Ok(native_push::parse_report(&cgi.body).ok_or_else(|| {
                    ApiError::infrastructure_unavailable(
                        "git receive-pack returned an unreadable report",
                    )
                })?)
            }
        };
        Ok::<_, ApiError>((exported, unpacked))
    };
    let (saved, body) = SavedPush::of(commands.body, &state.data_dir)?;
    let (mut exported, mut unpacked) = unpack(&refs, body, false).await?;
    if unpacked.as_ref().is_ok_and(GitReport::lacks_objects) {
        tracing::info!("retrying a push on one thread beside every request its listing named");
        drop(exported);
        (exported, unpacked) = unpack(&refs.with_editable(), saved.replay().await?, true).await?;
    }
    let report = match unpacked {
        Ok(report) if report.unpack == OUT_OF_MEMORY => {
            refused(&commands.updates, TOO_MUCH_TO_UNPACK)
        }
        Ok(report) => report,
        Err(response) => return Ok(response),
    };
    let mut statuses = Vec::with_capacity(commands.updates.len());
    for update in &commands.updates {
        let landed = report.refs.get(&update.refname).cloned();
        let status = match landed {
            _ if report.unpack != "ok" => Err(format!(
                "unpack failed: {}; fetch, then push again",
                report.unpack
            )),
            Some(Err(reason)) if report.lacks_objects() => {
                Err(format!("{reason}; fetch, then push again"))
            }
            Some(Err(reason)) => Err(reason),
            None => Err("Git did not report this ref".to_string()),
            Some(Ok(())) if commands.updates.len() != 1 => {
                Err("native Scope VCS accepts one ref per push".to_string())
            }
            Some(Ok(())) => settle(state, pusher, (&exported, selection.as_ref()), update)
                .await
                .map_err(|error| error.into_public_message()),
        };
        statuses.push((update.refname.clone(), status));
    }
    if !commands.client.report_status
        && let Some((refname, Err(reason))) = statuses.iter().find(|(_, status)| status.is_err())
    {
        return Err(ApiError::conflict(format!("{refname} rejected: {reason}")));
    }
    Ok(git_response(
        RECEIVE_RESULT,
        native_push::report_body(commands.client, &report.unpack, &statuses),
    ))
}

fn refused(updates: &[RefUpdate], reason: &str) -> GitReport {
    let refused = |update: &RefUpdate| (update.refname.clone(), Err(reason.to_string()));
    GitReport {
        unpack: "ok".to_string(),
        refs: updates.iter().map(refused).collect(),
    }
}

async fn settle(
    state: &AppState,
    pusher: &NativeGitPusher,
    (exported, selection): (&ExportedRepo, Option<&RequestBasePublicationHeaders>),
    update: &RefUpdate,
) -> Result<(), ApiError> {
    let new = update
        .new
        .clone()
        .ok_or_else(|| ApiError::bad_request("native Scope VCS does not delete refs over Git"))?;
    let repo = exported.as_ref().to_path_buf();
    let timeout = state.runtime_budgets.git_command_timeout();
    if update.refname == MAIN_GIT_REF {
        let old = update.old.clone();
        fetch_timing::phase(Phase::Inspect);
        let change = run_blocking(move || {
            native_push::ensure_commit(&repo, &new)?;
            if old.is_none() {
                native_push::ensure_complete(&repo, &new, timeout)?;
            }
            if let Some(old) = &old
                && !git_is_ancestor(&repo, old, &new, "check a Git fast-forward")?
            {
                return Err(ApiError::conflict(
                    "refs/heads/main only accepts fast-forward pushes; pull --rebase and push again",
                ));
            }
            let first_commit = match &old {
                Some(_) => None,
                None => GitHubMainRepo {
                    path: &repo,
                    timeout,
                }
                .commit(&new)?
                .map(|commit| NativeGitCommit {
                    oid: new.clone(),
                    object: commit.object,
                }),
            };
            let change = native_push::read_change(&repo, old.as_deref(), &new, timeout)?;
            Ok((change, first_commit))
        })
        .await?;
        fetch_timing::phase(Phase::Metadata);
        git_bridge::push_main(state, pusher, &exported.zone_heads, change).await?;
        if pusher.awaits_first_push() {
            git_bridge::prepare_first_copy(state, pusher);
        }
        return Ok(());
    }
    let branch = update
        .refname
        .strip_prefix(REQUEST_GIT_REF_PREFIX)
        .ok_or_else(|| {
            ApiError::bad_request(
                "native Scope VCS accepts pushes to refs/heads/main and refs/requests/<branch> only",
            )
        })?
        .to_string();
    let request = git_bridge::editable_request(state, pusher, &branch).await?;
    let base = match selection {
        Some(selection) => &selection.base,
        None => &request.change()?.base,
    };
    let stacked_on = base.parent_request_id().map(str::to_string);
    let parent = match stacked_on.clone() {
        Some(parent_id) => match exported.request_tips.get(&parent_id) {
            Some(tip) => Some(tip.clone()),
            None => return Err(git_bridge::unbuildable_parent(state, pusher, &parent_id).await),
        },
        None => None,
    };
    let tip = match &parent {
        Some(parent) => parent.oid.clone(),
        None => exported.main_oid().cloned().ok_or_else(|| {
            ApiError::conflict("fetch refs/heads/main before pushing a request branch")
        })?,
    };
    if let Some(selection) = selection {
        let moved = match (&selection.base, &parent) {
            (RequestBase::Main { review_base_oid }, _) => *review_base_oid != tip,
            (RequestBase::Request { revision_id, .. }, Some(parent)) => {
                *revision_id != parent.revision_id
            }
            (RequestBase::Request { .. }, None) => true,
        };
        if moved {
            return Err(ApiError::conflict(
                "the selected base moved since the restack; fetch, restack, and push again",
            ));
        }
    }
    let stacked_ref = parent.as_ref().map(|parent| parent.git_ref.clone());
    let old = exported
        .request_tips
        .get(&request.id)
        .map(|old| old.oid.clone());
    fetch_timing::phase(Phase::Inspect);
    let (base, mut change, kept) = run_blocking(move || {
        native_push::ensure_commit(&repo, &new)?;
        let base = native_push::merge_base(&repo, &tip, &new, timeout)?;
        let base = match (base, stacked_ref) {
            (Some(base), None) => base,
            (Some(base), Some(_)) if base == tip => base,
            (_, Some(parent_ref)) => {
                return Err(ApiError::conflict(format!(
                    "this request is stacked on {parent_ref}, which moved to {tip}; run scope request restack, or rebase onto {parent_ref}, then push again"
                )));
            }
            (None, None) => {
                return Err(ApiError::conflict(
                    "request branches must start from a recent refs/heads/main commit; fetch, rebase onto refs/heads/main, then push again",
                ));
            }
        };
        let kept = match old {
            Some(old) => native_push::keeps_tree(&repo, &old, (&base, &new), timeout)?,
            None => true,
        };
        let change = native_push::read_change(&repo, Some(&base), &new, timeout)?;
        Ok((base, change, kept))
    })
    .await?;
    let revision_base = match parent {
        Some(parent) => (parent.base_zone_seqs, Some(parent.revision_id)),
        None => (
            exported.commit_seqs.get(&base).cloned().ok_or_else(|| {
                ApiError::conflict(
                    "request branches must start from a fetched refs/heads/main commit; fetch and rebase",
                )
            })?,
            None,
        ),
    };
    let git_blobs = std::mem::take(&mut change.git_blobs);
    let ops = change.ops.clone();
    let building = git_bridge::pushed_tree(state, exported, &base, (ops, git_blobs));
    let push = RequestPush {
        exported_revision_id: exported.revision_of(&request.id).map(str::to_string),
        request,
        base_oid: base.clone(),
        base: revision_base,
        stacked_on,
        change,
        kept_old_tree: kept,
    };
    fetch_timing::phase(Phase::Metadata);
    save_request(state, pusher, (push, building), selection).await
}

async fn save_request(
    state: &AppState,
    pusher: &NativeGitPusher,
    (push, building): (
        RequestPush,
        impl Future<Output = Result<PushedTree, ApiError>>,
    ),
    selection: Option<&RequestBasePublicationHeaders>,
) -> Result<(), ApiError> {
    let RequestPush {
        request,
        exported_revision_id,
        base_oid,
        base,
        stacked_on,
        change,
        kept_old_tree,
    } = push;
    let saving = git_bridge::push_request(
        state,
        pusher,
        (&request, exported_revision_id.as_deref()),
        (base, change, kept_old_tree),
        selection,
    );
    let (tree, revision_id) = futures_util::future::join(building, saving).await;
    let revision_id = revision_id?;
    fetch_timing::phase(Phase::Materialize);
    let remembered = async {
        let pushed = PushedCommit {
            revision_id,
            parent_oid: base_oid,
            stacked_on,
            tree: tree?,
        };
        git_bridge::remember_request_push(state, pusher, &request, pushed).await
    };
    if let Err(error) = remembered.await {
        tracing::warn!(
            error = error.operator_diagnostic(),
            "the next ref listing rebuilds this pushed request"
        );
    }
    Ok(())
}
