use super::{
    BARE_REPO, BlobPacks, GIT_EXPORT_DIR, Names, Packs, Scope, pack_dir, private_temp_dir,
};
use crate::{
    error::ApiError,
    git::{
        command::{git_command_output_with_timeout, init_bare},
        run_blocking,
    },
    state::AppState,
    vcs::access::NativeRepo,
};
use scope_vcs::ObjectId;
use std::{
    collections::BTreeMap,
    path::Path,
    process::Command,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};

const QUIET: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });

impl Packs {
    pub(super) fn combined(
        &self,
        root: &Path,
        (oids, names): (BTreeMap<ObjectId, String>, &Names),
        timeout: Duration,
    ) -> Result<Self, ApiError> {
        let Some(source) = &self.dir else {
            return Ok(Self::default());
        };
        let dir = private_temp_dir(root)?;
        let repo = dir.path().join(BARE_REPO);
        init_bare(&repo, timeout)?;
        let input = oids.iter().map(|(id, oid)| {
            let name = names.get(id).map_or("", String::as_str);
            format!("{oid} {}\n", name.replace('\n', " "))
        });
        git_command_output_with_timeout(
            Command::new("git")
                .env(
                    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                    source.path().join(BARE_REPO).join("objects"),
                )
                .arg("--git-dir")
                .arg(&repo)
                .args([
                    "pack-objects",
                    "--quiet",
                    "--threads=4",
                    "--window-memory=64m",
                ])
                .arg(pack_dir(&repo).join("pack")),
            Some(input.collect::<String>().into_bytes()),
            timeout,
        )
        .inspect_err(|error| {
            tracing::warn!(
                error = error.operator_diagnostic(),
                packs = self.count,
                "keeping separate Git blob packs that could not be combined"
            );
        })?;
        Self::of(dir, oids)
    }
}

impl BlobPacks {
    pub(super) fn replace(&self, scope: &Scope, packs: &Arc<Packs>, combined: Packs) {
        if let Some(entry) = self.entries().holding(scope, packs) {
            entry.packs = Arc::new(combined);
        }
    }
}

pub(super) async fn combined(
    state: &AppState,
    packs: &Arc<Packs>,
    names: Names,
    timeout: Duration,
) -> Option<Packs> {
    let (root, packs) = (state.data_dir.join(GIT_EXPORT_DIR), packs.clone());
    let combine = move || packs.combined(&root, (packs.oids.clone(), &names), timeout);
    run_blocking(combine).await.ok()
}

pub(in crate::vcs::git_export) fn combine_later(
    state: &AppState,
    repo: &NativeRepo,
    packs: Arc<Packs>,
    names: impl FnOnce() -> Names,
) {
    let scope = Scope::main(repo);
    let kept = state.blob_packs.entries().holding(&scope, &packs).is_some();
    if packs.count < 2 || !kept || packs.being_combined.load(Relaxed) {
        return;
    }
    let (state, names) = (state.clone(), names());
    let named = packs.oids.keys().filter(|id| names.contains_key(id));
    if named.count() < packs.oids.len() / 2 || packs.being_combined.swap(true, Relaxed) {
        return;
    }
    let packs = Arc::downgrade(&packs);
    tokio::spawn(async move {
        tokio::time::sleep(QUIET).await;
        let Ok(_turn) = state.blob_packs.combining.acquire().await else {
            return;
        };
        let blob_packs = &state.blob_packs;
        let Some(packs) = packs.upgrade() else {
            return;
        };
        if blob_packs.entries().holding(&scope, &packs).is_none() {
            return;
        }
        let timeout = state.runtime_budgets.git_command_timeout();
        if let Some(combined) = combined(&state, &packs, names, timeout).await {
            blob_packs.replace(&scope, &packs, combined);
        }
    });
}
