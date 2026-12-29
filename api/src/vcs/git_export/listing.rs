use super::{
    ExportedRepo, MainAnchor, RequestTip,
    anchored::{Listed, advertised, chain_of, listed, query},
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_postgres::db::NativeAnchorQuery;
use std::{collections::BTreeSet, io::Write as _};

impl ExportedRepo {
    async fn also_starting_at(self, oid: String) -> Result<Self, ApiError> {
        crate::git::run_blocking(move || {
            let shallow = self.repo.join("shallow");
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(shallow)
                .map_err(ApiError::internal)?;
            writeln!(file, "{oid}").map_err(ApiError::internal)?;
            Ok(self)
        })
        .await
    }
}

pub(in crate::vcs) async fn list_refs(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
) -> Result<ExportedRepo, ApiError> {
    match listed(state, repo, tips).await? {
        Listed::Current(mut current) => {
            let main = current.chain.first().map(|main| &main.commit.oid);
            if let Some(downloaded) = downloaded_chain(state, repo, main).await? {
                current.chain = downloaded;
            }
            advertised(state, current).await
        }
        Listed::Exported(exported) => {
            let downloaded = downloaded_chain(state, repo, exported.main_oid()).await?;
            let start = downloaded.and_then(|mut chain| chain.pop());
            match start.filter(|start| start.commit.has_parent()) {
                Some(start) => exported.also_starting_at(start.commit.oid).await,
                None => Ok(exported),
            }
        }
    }
}

async fn downloaded_chain(
    state: &AppState,
    repo: &NativeRepo,
    main: Option<&String>,
) -> Result<Option<Vec<MainAnchor>>, ApiError> {
    let Some(main) = main else {
        return Ok(None);
    };
    let target = repo.git_anchor_target();
    let wants = BTreeSet::from([main.clone()]);
    let query = NativeAnchorQuery {
        wants: Some(&wants),
        ..query(target.scope, &[], &[])
    };
    let store = state.metadata.native_vcs();
    let mut chain = chain_of(&store.git_anchors(target, query).await?.chain);
    let listed = chain.iter().position(|anchor| anchor.commit.oid == *main);
    Ok(listed.map(|listed| chain.split_off(listed)))
}
