use super::{Comparison, GitHubMainSyncer, MainSyncStop};
use crate::{git::github_main::TreeMerge, vcs::git_bridge::GitPushChange};
use scope_domain::{
    github::main_sync::{
        github_refused_file_message, github_unimportable_file_message, github_unmergeable_message,
    },
    repo_control::{is_agent_context_path, is_request_protected_path},
};
use scope_vcs::{DeltaOp, PathRejectionReason, WriteTarget};
use std::collections::BTreeSet;

impl Comparison {
    pub(super) fn without_settled_protected_files(
        &self,
        head: &str,
        mut change: GitPushChange,
    ) -> Result<GitPushChange, MainSyncStop> {
        let protected = |op: &DeltaOp| is_request_protected_path(op.path());
        if !change.ops.iter().any(protected) {
            return Ok(change);
        }
        let git = self.git();
        let TreeMerge { tree, conflicts } = git.merge_by_path(head, &self.github)?;
        let mut unsettled = git
            .changed_paths(head, &tree)?
            .into_iter()
            .chain(conflicts)
            .collect::<BTreeSet<_>>();
        let (kept, settled) = change
            .ops
            .into_iter()
            .partition::<Vec<_>, _>(|op| !protected(op) || unsettled.contains(git_path(op)));
        for op in &kept {
            unsettled.remove(git_path(op));
        }
        if !settled.is_empty() && !unsettled.is_empty() {
            let unsettled = unsettled.into_iter().collect::<Vec<_>>();
            return Err(MainSyncStop::Paused(github_unmergeable_message(&unsettled)));
        }
        let uploaded = kept
            .iter()
            .filter_map(|op| match op {
                DeltaOp::Upsert { object_id, .. } => Some(*object_id),
                DeltaOp::Delete { .. } => None,
            })
            .collect::<BTreeSet<_>>();
        change
            .uploads
            .retain(|object| uploaded.contains(&object.object_id));
        change.ops = kept;
        Ok(change)
    }
}

impl GitHubMainSyncer<'_> {
    pub(super) fn file_refusal(&self, target: WriteTarget, ops: &[DeltaOp]) -> Option<String> {
        let repo = &self.writer.repo;
        let refused = |target: WriteTarget, op: &DeltaOp| {
            let zone = target.authorize_op(&repo.repo_config, &repo.view, op);
            zone.err()
        };
        let (op, rejection) = ops
            .iter()
            .find_map(|op| refused(target, op).map(|rejection| (op, rejection)))?;
        let path = op.path();
        let importing = matches!(
            target,
            WriteTarget::FirstMain | WriteTarget::FirstPrivateImport
        );
        if rejection.reason != PathRejectionReason::ProtectedPath {
            let refusal = format!("Scope cannot bring in this GitHub change: {rejection}.");
            return Some(match importing {
                true => refusal,
                false => github_refused_file_message(&refusal, None),
            });
        }
        if self.can_import_tools
            && target == WriteTarget::FirstMain
            && refused(WriteTarget::FirstPrivateImport, op).is_none()
        {
            return Some(scope_domain::github::main_sync::GITHUB_AGENT_TOOLS_CONSENT.to_string());
        }
        if importing {
            return Some(github_unimportable_file_message(path));
        }
        let keeper = if refused(WriteTarget::Main, op).is_none() {
            Some("a maintainer with the full view")
        } else {
            let owner = refused(WriteTarget::OwnerMain, op).is_none();
            owner.then_some("the repository owner")
        };
        let role = match is_agent_context_path(path) {
            true => "guides coding agents",
            false => "is reserved",
        };
        let refusal = format!("{path} {role}, so Scope cannot bring in GitHub's version of it.");
        Some(github_refused_file_message(&refusal, keeper))
    }
}

fn git_path(op: &DeltaOp) -> &str {
    op.path().as_str().trim_start_matches('/')
}
