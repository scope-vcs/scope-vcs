use super::{
    GitPushChange, MAIN_GIT_REF, NativeGitPusher, PushedTree, REQUEST_GIT_REF_PREFIX, ReceivedPush,
    RequestRefs, SentPush, ZoneSeqs, editable_request, git_export, read_unchanged, request_tips,
};
use crate::{
    error::ApiError, state::AppState,
    use_cases::request_base_publication::RequestBasePublicationHeaders,
};
use scope_domain::requests::{Request, RequestBase};
use std::collections::BTreeSet;

pub(crate) struct RequestPush {
    pub(crate) request: Request,
    pub(crate) exported_revision_id: Option<String>,
    pub(crate) base_oid: String,
    pub(crate) base: (ZoneSeqs, Option<String>),
    pub(crate) stacked_on: Option<String>,
    pub(crate) change: GitPushChange,
    pub(crate) kept_old_tree: bool,
}

pub(crate) enum DirectPush {
    Main(ZoneSeqs, GitPushChange),
    Request(Box<RequestPush>, PushedTree),
}

pub(crate) async fn read_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    (refname, selection): (&str, Option<&RequestBasePublicationHeaders>),
    sent: SentPush,
) -> Option<DirectPush> {
    let reading = async {
        if refname == MAIN_GIT_REF {
            return main_push(state, pusher, sent).await;
        }
        request_push(state, pusher, (refname, selection), sent).await
    };
    let read = read_unchanged(state, &pusher.repo, reading).await;
    read.unwrap_or_else(|error| {
        let reason = error.operator_diagnostic();
        tracing::warn!(%reason, "receiving a push through Git that could not be read directly");
        None
    })
}

async fn main_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    sent: SentPush,
) -> Result<Option<DirectPush>, ApiError> {
    let old = sent.old.clone();
    let received = git_export::receive_direct(state, &pusher.repo, Vec::new(), sent).await?;
    let onto_main = |push: &ReceivedPush| push.onto_newest && old.as_ref() == Some(&push.base_oid);
    let received = received.filter(onto_main);
    Ok(received.map(|push| DirectPush::Main(push.heads, push.change)))
}

async fn request_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    (refname, selection): (&str, Option<&RequestBasePublicationHeaders>),
    sent: SentPush,
) -> Result<Option<DirectPush>, ApiError> {
    let branch = refname
        .strip_prefix(REQUEST_GIT_REF_PREFIX)
        .filter(|_| git_export::valid_git_ref(refname));
    let Some(branch) = branch else {
        return Ok(None);
    };
    let Ok(request) = editable_request(state, pusher, branch).await else {
        return Ok(None);
    };
    let base = match selection {
        Some(selection) => &selection.base,
        None => &request.change()?.base,
    };
    let RequestBase::Main { review_base_oid } = base else {
        return Ok(git_export::through_git("stacked request"));
    };
    let viewer = (&pusher.access, Some(pusher.user_id.as_str()));
    let refs = RequestRefs::Named(BTreeSet::from([branch.to_string()]));
    let tips = request_tips(state, &pusher.repo, viewer, &refs).await?;
    if tips.is_empty() && sent.old.is_some() {
        return Ok(None);
    }
    let Some(push) = git_export::receive_direct(state, &pusher.repo, tips, sent).await? else {
        return Ok(None);
    };
    let onto_selected = push.onto_newest && *review_base_oid == push.base_oid;
    if selection.is_some() && !onto_selected {
        return Ok(None);
    }
    let saving = RequestPush {
        request,
        exported_revision_id: push.revision_id,
        base_oid: push.base_oid,
        base: (push.base_seqs, None),
        stacked_on: None,
        change: push.change,
        kept_old_tree: push.kept_old_tree,
    };
    Ok(Some(DirectPush::Request(Box::new(saving), push.tree)))
}
