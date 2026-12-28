use super::{
    DirectPack, ExportedRepo, GitRead, NativeGitReader, PushListing, RequestRefs, exported_read,
    git_export, read_unchanged, request_tips,
};
use crate::{
    error::ApiError,
    git::{
        fetch_timing::{self, Phase},
        upload::direct::{PlainFetch, RefListing},
    },
    state::AppState,
};
use std::collections::BTreeMap;

pub(crate) enum GitAnswer {
    Exported(ExportedRepo),
    Listed(RefListing, BTreeMap<String, String>),
    Sent(PlainFetch, DirectPack),
}

async fn direct_pack(
    state: &AppState,
    reader: &NativeGitReader,
    PlainFetch { round, .. }: &PlainFetch,
) -> Result<Option<DirectPack>, ApiError> {
    let repo = &reader.repo;
    let Some(recent) = git_export::recent_request(state, repo, round) else {
        return Ok(git_export::main_pack(state, repo, round).await);
    };
    let viewer = (&reader.access, reader.viewer_user_id.as_deref());
    let tips = request_tips(state, repo, viewer, &RequestRefs::Every).await?;
    Ok(git_export::request_pack(state, repo, (round, recent), &tips).await)
}

pub(crate) async fn answer_read(
    state: &AppState,
    reader: &NativeGitReader,
    mut wanted: GitRead,
) -> Result<GitAnswer, ApiError> {
    let repo = &reader.repo;
    let answer = async {
        match &mut wanted {
            GitRead::List(refs, shown) => {
                if let Some(shown) = shown.take() {
                    fetch_timing::phase(Phase::Metadata);
                    let viewer = (&reader.access, reader.viewer_user_id.as_deref());
                    let tips = request_tips(state, repo, viewer, refs).await?;
                    return Ok(match git_export::list_push_refs(state, repo, tips).await? {
                        PushListing::Current { refs, .. } => GitAnswer::Listed(shown, refs),
                        PushListing::Exported(exported) => GitAnswer::Exported(*exported),
                    });
                }
            }
            GitRead::Fetch { plain, .. } => {
                fetch_timing::phase(Phase::Metadata);
                if let Some(plain) = plain.take()
                    && let Some(pack) = direct_pack(state, reader, &plain).await?
                {
                    return Ok(GitAnswer::Sent(plain, pack));
                }
            }
        }
        exported_read(state, reader, wanted)
            .await
            .map(GitAnswer::Exported)
    };
    read_unchanged(state, repo, answer).await
}
