use super::{
    checkout::Workspace,
    client::NativeRemote,
    push::{enforce_policy, stage},
    scan::verified_scan,
};
use crate::error::CliError;
use scope_domain::views::ViewId;
use scope_vcs::{
    DeltaOp, NativeRequestRevisionRequest, NativeRequestRevisionResponse, UploadedObject,
};
use std::collections::BTreeSet;

pub(crate) fn push_request_revision(
    remote: &NativeRemote<'_>,
    workspace: &mut Workspace,
    (request_id, view): (&str, &ViewId),
    message: &str,
    allow_empty: bool,
) -> anyhow::Result<Option<NativeRequestRevisionResponse>> {
    let scanned = verified_scan(&workspace.root, &workspace.marker.files, &|path| {
        workspace.added_zone(path)
    })?;
    if scanned.changes.is_empty() {
        if !allow_empty {
            return Err(CliError::usage(
                "nothing to push; edit files in this workspace before pushing a request revision",
            )
            .into());
        }
        workspace.marker.request = Some(request_id.to_string());
        workspace.marker.save(&workspace.root, &workspace.store)?;
        return Ok(None);
    }
    enforce_policy(workspace, view, &scanned.changes)?;
    let staged = stage(workspace, &scanned.changes)?;
    let uploaded_objects = staged
        .ops
        .iter()
        .filter_map(|op| match op {
            DeltaOp::Upsert { object_id, .. } => Some(*object_id),
            DeltaOp::Delete { .. } => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|object_id| {
            Ok(UploadedObject {
                object_id,
                bytes: workspace.store.read_object(&object_id)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let response = remote.request_revision(
        &workspace.marker.view,
        request_id,
        NativeRequestRevisionRequest {
            base_zone_seqs: workspace.marker.frontier.clone(),
            ops: staged.ops,
            uploaded_objects,
            message: message.to_string(),
            expected_incarnation_id: workspace.marker.incarnation_id.clone(),
            expected_base_version: None,
            base_revision_id: None,
        },
    )?;
    workspace.marker.request = Some(response.request_id.clone());
    workspace.marker.save(&workspace.root, &workspace.store)?;
    Ok(Some(response))
}
