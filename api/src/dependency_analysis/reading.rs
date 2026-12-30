use super::{
    analyzer::{KnownFilesMisled, analyze_snapshot},
    snapshot::{Contents, Snapshot, SnapshotInputs, materialize},
};
use crate::state::AppState;
use scope_dependency_analyzer::file_memory::{LEARNED_FINDINGS_FILE, MAX_FILE_MEMORY_BYTES};
use scope_domain::{dependency_graph::DependencyGraph, repository::RepositoryIncarnation};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::DependencySnapshotFile;
use std::{fs, io::Read as _, sync::Arc};

pub(super) struct Reading<'a, Held> {
    pub(super) state: &'a AppState,
    pub(super) incarnation: &'a RepositoryIncarnation,
    pub(super) contents: Contents<'a>,
    pub(super) files: &'a [DependencySnapshotFile],
    pub(super) commit_oid: &'a str,
    pub(super) held_while_analyzing: Held,
    pub(super) cancellation: &'a ProcessCancellation,
}

impl<Held: Clone + Send + 'static> Reading<'_, Held> {
    pub(super) async fn graph(&self) -> anyhow::Result<(DependencyGraph, Snapshot)> {
        let known = self.state.dependency_cache.file_findings(self.incarnation);
        match self.graph_with(known).await {
            Err(error) if error.is::<KnownFilesMisled>() => {
                let cache = &self.state.dependency_cache;
                cache.forget_file_findings(self.incarnation);
                self.graph_with(None).await
            }
            read => read,
        }
    }

    async fn graph_with(
        &self,
        known: Option<Arc<Vec<u8>>>,
    ) -> anyhow::Result<(DependencyGraph, Snapshot)> {
        let snapshot = materialize(
            self.state,
            self.incarnation,
            self.contents,
            (self.files, SnapshotInputs::All),
            known,
            self.cancellation.clone(),
        )
        .await?;
        let (commit_oid, cancellation) = (self.commit_oid.to_owned(), self.cancellation.clone());
        let held = self.held_while_analyzing.clone();
        let (graph, snapshot, learned) = tokio::task::spawn_blocking(move || {
            let _held = held;
            let graph = analyze_snapshot(&snapshot, &commit_oid, &cancellation)?;
            let every_language = graph.extractor_versions.includes_polyglot_extractor();
            let learned = every_language.then(|| learned_findings(&snapshot));
            anyhow::Ok((graph, snapshot, learned))
        })
        .await??;
        if let Some(learned) = learned.flatten() {
            let cache = &self.state.dependency_cache;
            cache.keep_file_findings(self.incarnation, learned);
        }
        Ok((graph, snapshot))
    }
}

fn learned_findings(snapshot: &Snapshot) -> Option<Vec<u8>> {
    let learned = snapshot.file_memory.as_ref()?.join(LEARNED_FINDINGS_FILE);
    let mut findings = Vec::new();
    fs::File::open(learned)
        .ok()?
        .take(MAX_FILE_MEMORY_BYTES as u64 + 1)
        .read_to_end(&mut findings)
        .ok()?;
    Some(findings)
}
