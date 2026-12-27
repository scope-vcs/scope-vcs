use super::rows::NativeRowExt;
use super::{
    anchors::{carry_view_anchor, forget_view_anchors},
    commit::{NativeCommit, commit_zones, fence_repository, lock_repository, publish_objects},
    github_sync::main_position,
    manifests::{ManifestEdit, edit_manifest},
    request_tips::forget_every_request_tip,
};
use crate::db::{
    dependency_analysis::enqueue_current_dependency_analysis,
    sql::{PgConnExt, RowExt},
};
use crate::{db::NativeVcsStore, error::PostgresError};
use scope_domain::{policy::ScopePath, views::ZoneId};
use scope_vcs::CommittedZone;
use sea_orm::DatabaseTransaction;
use std::collections::{BTreeMap, BTreeSet};

impl NativeVcsStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "native_vcs_rebuild_zones"))]
    pub async fn rebuild_zones(
        &self,
        rebuild: NativeCommit,
        purged: BTreeMap<ZoneId, Vec<ScopePath>>,
        decision: Option<&crate::db::VisibilityDecision<'_>>,
    ) -> Result<BTreeMap<ZoneId, CommittedZone>, PostgresError> {
        let views = rebuild.repo_config.views();
        let stale = views
            .iter()
            .map(|definition| &definition.id)
            .filter(|view| {
                !views.is_full(view)
                    && views
                        .view_zones(view)
                        .iter()
                        .any(|zone| purged.contains_key(zone))
            })
            .map(|view| view.as_str().to_string())
            .collect::<Vec<_>>();
        let access = decision.map(|_| crate::db::locks::RepositoryLock::MainWrite);
        let tx = self
            .begin_locked_with(&rebuild.repo_id, "rebuild", access)
            .await?;
        if let Some(decision) = decision {
            if decision.repo.repository_id() != rebuild.repo_id
                || decision.repo.incarnation_id() != rebuild.incarnation_id
            {
                return Err(PostgresError::conflict(
                    "visibility request belongs to another repository",
                ));
            }
            decision.record(&tx, Some(&rebuild.repo_config)).await?;
        }
        fence_repository(
            &tx,
            &rebuild.repo_id,
            &rebuild.incarnation_id,
            Some(&rebuild.repo_config),
        )
        .await?;
        for zone in &rebuild.zones {
            let head = zone_head(&tx, &rebuild.repo_id, &zone.zone).await?;
            if head != zone.expected_head {
                return Err(PostgresError::conflict(format!(
                    "zone {} moved during the native zone rebuild; retry",
                    zone.zone
                )));
            }
        }
        if !purged.is_empty() {
            tx.pg_exec(
                "UPDATE scope_vcs_delta_log d SET ops_json = h.ops_json, archived_ops_hash = NULL
                 FROM scope_vcs_history h WHERE d.repo_id = $1 AND d.archived_ops_hash IS NOT NULL
                   AND (h.repo_id,h.zone_id,h.zone_seq) = (d.repo_id,d.zone_id,d.zone_seq)",
                vec![rebuild.repo_id.as_str().into()],
            )
            .await?;
            tx.pg_exec(
                "DELETE FROM scope_vcs_history_segments WHERE repo_id = $1",
                vec![rebuild.repo_id.as_str().into()],
            )
            .await?;
        }
        let mut dropped = BTreeMap::new();
        for (zone, paths) in &purged {
            dropped.insert(
                zone,
                purge_paths(&tx, &rebuild.repo_id, zone, paths, rebuild.occurred_at_unix).await?,
            );
        }
        let before = main_position(&tx, &rebuild.repo_id).await?;
        let heads = commit_zones(&tx, &rebuild).await?;
        let after = main_position(&tx, &rebuild.repo_id).await?;
        let full = views.full().as_str();
        let target = (
            rebuild.repo_id.as_str(),
            rebuild.incarnation_id.as_str(),
            full,
        );
        if !purged.is_empty() {
            carry_view_anchor(&*tx, target, (&before, &after)).await?;
        }
        if !stale.is_empty() {
            forget_view_anchors(&*tx, (target.0, target.1), stale).await?;
        }
        publish_objects(&tx, &rebuild, &heads).await?;
        for (zone, ids) in dropped {
            drop_unreferenced_objects(&tx, (&rebuild.repo_id, zone), ids, false).await?;
        }
        let purged_zones = purged
            .keys()
            .map(|zone| zone.as_str().to_string())
            .collect::<Vec<_>>();
        tx.pg_exec(
            "UPDATE scope_vcs_zone_frontiers
             SET policy_digest = $2,
                 history_floor_seq = CASE WHEN zone_id = ANY($3::text[]) THEN head_seq - 1
                                          ELSE history_floor_seq END
             WHERE repo_id = $1 AND head_seq > 0",
            vec![
                rebuild.repo_id.as_str().into(),
                rebuild.policy_digest.as_str().into(),
                purged_zones.into(),
            ],
        )
        .await?;
        forget_every_request_tip(&*tx, (target.0, target.1)).await?;
        if !heads.is_empty() || decision.is_some() {
            tx.pg_exec(
                "UPDATE scope_repositories
                 SET change_version = change_version + 1,
                     content_version = change_version + 1
                 WHERE id = $1",
                vec![rebuild.repo_id.as_str().into()],
            )
            .await?;
            let now_unix = u64::try_from(rebuild.occurred_at_unix).unwrap_or_default();
            if heads.is_empty() {
                enqueue_current_dependency_analysis(&*tx, &rebuild.repo_id, now_unix).await?;
            } else {
                super::advance_main(&tx, &rebuild.repo_id, now_unix).await?;
            }
        }
        tx.commit().await?;
        Ok(heads)
    }
}

async fn zone_head(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
) -> Result<u64, PostgresError> {
    tx.pg_one(
        "SELECT head_seq FROM scope_vcs_zone_frontiers WHERE repo_id = $1 AND zone_id = $2",
        vec![repo_id.into(), zone.as_str().into()],
    )
    .await?
    .map_or(Ok(0), |row| row.seq("head_seq"))
}

async fn purge_paths(
    tx: &DatabaseTransaction,
    repo_id: &str,
    zone: &ZoneId,
    paths: &[ScopePath],
    occurred_at_unix: i64,
) -> Result<Vec<String>, PostgresError> {
    let raw = paths
        .iter()
        .map(|path| path.as_str().to_string())
        .collect::<Vec<_>>();
    let dropped = tx
        .pg_all(
            "DELETE FROM scope_vcs_path_versions
             WHERE repo_id = $1 AND zone_id = $2 AND path = ANY($3::text[])
             RETURNING object_id",
            vec![repo_id.into(), zone.as_str().into(), raw.clone().into()],
        )
        .await?
        .into_iter()
        .filter_map(|row| row.col::<Option<String>>("object_id").transpose())
        .collect::<Result<BTreeSet<_>, _>>()?;
    tx.pg_exec(
        "WITH stripped AS (
           UPDATE scope_vcs_delta_log
           SET has_other_zones = TRUE, ops_json = (
             SELECT COALESCE(jsonb_agg(kept.op ORDER BY kept.position), '[]'::jsonb)
             FROM jsonb_array_elements(ops_json) WITH ORDINALITY AS kept(op, position)
             WHERE NOT (kept.op->>'path' = ANY($3::text[]))
           )
           WHERE repo_id = $1 AND zone_id = $2 AND EXISTS (
             SELECT 1 FROM jsonb_array_elements(ops_json) AS purged(op)
             WHERE purged.op->>'path' = ANY($3::text[])
           )
           RETURNING repo_seq
         )
         UPDATE scope_vcs_delta_log SET has_other_zones = TRUE
         WHERE repo_id = $1 AND zone_id <> $2
           AND repo_seq IN (SELECT repo_seq FROM stripped)",
        vec![repo_id.into(), zone.as_str().into(), raw.clone().into()],
    )
    .await?;
    let mut removed = raw;
    removed.sort_unstable();
    removed.dedup();
    edit_manifest(
        tx,
        repo_id,
        zone,
        ManifestEdit::Remove(removed),
        occurred_at_unix,
    )
    .await?;
    Ok(dropped.into_iter().collect())
}

pub(super) async fn drop_unreferenced_objects(
    tx: &DatabaseTransaction,
    (repo_id, zone): (&str, &ZoneId),
    ids: Vec<String>,
    keep_open_requests: bool,
) -> Result<u64, PostgresError> {
    if ids.is_empty() {
        return Ok(0);
    }
    let dropped = tx
        .pg_one(
            "WITH dropped AS (
               DELETE FROM scope_vcs_objects object
               WHERE object.repo_id = $1 AND object.zone_id = $2
                 AND object.object_id = ANY(ARRAY(
                   SELECT unnest($3::text[])
                   EXCEPT
                   SELECT version.object_id FROM scope_vcs_path_versions version
                   WHERE version.repo_id = $1 AND version.zone_id = $2
                     AND version.object_id = ANY($3::text[])
                 ))
                 AND NOT ($4 AND EXISTS (
                   SELECT 1 FROM scope_vcs_request_objects requested
                   JOIN scope_vcs_request_revisions revision
                     ON revision.revision_id = requested.revision_id
                   JOIN scope_requests request ON request.id = revision.request_id
                   WHERE requested.repo_id = $1 AND requested.zone_id = $2
                     AND requested.object_id = object.object_id
                     AND request.merged_at_unix IS NULL AND request.closed_at_unix IS NULL
                 ))
               RETURNING object.object_id
             ),
             unpinned AS (
               DELETE FROM scope_vcs_request_objects requested USING dropped
               WHERE requested.repo_id = $1 AND requested.zone_id = $2
                 AND requested.object_id = dropped.object_id
             )
             SELECT count(*) AS dropped FROM dropped",
            vec![
                repo_id.into(),
                zone.as_str().into(),
                ids.into(),
                keep_open_requests.into(),
            ],
        )
        .await?
        .ok_or_else(|| PostgresError::internal_message("object drop returned no count"))?
        .col::<i64>("dropped")?;
    Ok(u64::try_from(dropped).unwrap_or_default())
}

pub(in crate::db) async fn release_request_objects(
    tx: &DatabaseTransaction,
    request: (&str, &str),
) -> Result<(), PostgresError> {
    let (repo_id, request_id) = request;
    lock_repository(tx, repo_id).await?;
    let mut released = BTreeMap::<String, Vec<String>>::new();
    for row in tx
        .pg_all(
            "DELETE FROM scope_vcs_request_objects requested
             USING scope_vcs_request_revisions revision
             WHERE revision.revision_id = requested.revision_id AND revision.request_id = $1
             RETURNING requested.zone_id, requested.object_id",
            vec![request_id.into()],
        )
        .await?
    {
        released
            .entry(row.col("zone_id")?)
            .or_default()
            .push(row.col("object_id")?);
    }
    for (zone, ids) in released {
        let zone = ZoneId::parse(&zone).map_err(PostgresError::from)?;
        drop_unreferenced_objects(tx, (repo_id, &zone), ids, true).await?;
    }
    Ok(())
}
