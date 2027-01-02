import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const directory = 'crates/scope-postgres/src/migrations';
const lockPath = `${directory}/sources.lock.json`;
const mainRefs = ['refs/remotes/scope/main', 'refs/remotes/origin/main'];
export const migrationDigest = (contents) => createHash('sha256').update(contents).digest('hex');
const isDefinition = (name) => /^m\d+_[a-z0-9_]+\.(rs|sql|txt)$/.test(name);
export const retiredLockEntries = new Set([
  'baseline_ledger.txt', 'current_schema.sql', 'm0043_retire_git_manifests.rs',
  'm0044_request_attention.rs', 'm0045_dependency_analysis.rs',
  'm0046_drop_attempt_token_expiry.rs', 'm0047_drop_git_manifest_orphan_jobs.rs',
  'm0048_run_attempt_active_state_indexes.rs', 'm0049_run_execution_invariants.rs',
  'm0050_cache_upload_cleanup_leases.rs', 'm0051_request_media_budget_release.rs',
  'm0052_retire_apply_changes_permission.rs', 'm0053_request_ref_cleanup.rs',
  'm0054_request_attention_revision.rs', 'm0055_request_checks.rs', 'm0056_request_auto_merge.rs',
  'm0057_repository_invite_links.rs', 'm0058_repository_invite_emails.rs',
  'm0059_worker_history_permissions.rs', 'm0060_capacity_retries.rs',
  'm0061_public_request_check_source.rs', 'm0062_request_run_source_base.rs',
  'm0063_account_deletion.rs', 'm0064_repository_content_version.rs',
  'm0065_request_revision_rewrites.rs', 'm0066_native_runs_accounts.rs',
  'm0067_provider_neutral_request_checks.rs', 'm0068_github_connections.rs',
  'm0069_github_request_checks.rs', 'm0070_github_setup_checks_and_workflow_runs.rs',
  'm0071_public_check_commits.rs', 'm0072_github_run_imports.rs', 'm0073_github_workflow_jobs.rs',
  'm0074_history_path_indexes.rs', 'm0075_incremental_projection_read_models.rs',
  'm0076_view_ids.rs', 'm0077_custom_views.rs', 'm0078_repo_config_version.rs',
  'm0079_request_views.rs', 'm0080_github_workflow_job_reads.rs', 'm0081_github_job_log_reads.rs',
  'm0082_github_workflow_run_list.rs', 'm0083_request_workflow_changes.rs',
  'm0084_bridged_ledger.txt', 'm0084_current_schema_baseline.sql', 'm0084_request_review_bases.rs',
  'm0085_request_check_identity.rs', 'm0086_private_request_stacks.rs',
  'm0087_stack_auto_merge_stop_reasons.rs', 'm0088_request_navigation_children_index.rs',
  'm0089_contribution_request_stacks.rs', 'm0090_job_traceparents.rs',
  'm0091_media_reconcile_once.rs', 'm0092_request_discussion_line_anchors.rs',
  'm0093_github_main_publication.rs', 'm0094_github_carrier_pull_requests.rs',
  'm0095_github_review_imports.rs', 'm0096_github_review_bot_gate.rs',
  'm0097_review_bot_status_carriers.rs', 'm0098_live_file_views.rs', 'm0099_request_object_pool.rs',
  'm0100_head_only_run_sources.rs', 'm0101_main_pool_packs.rs', 'm0102_projection_file_symlinks.rs',
  'm0103_review_request_times.rs', 'm0104_request_revision_diff_stats.rs',
  'm0105_view_pool_packs.rs', 'm0106_git_fetch_advertisements.rs',
  'm0107_delete_request_bundles.rs', 'm0108_github_pull_request_merges.rs',
  'm0109_main_advanced_by.rs', 'm0110_request_diff_renames.rs', 'm0111_remove_native_runs.rs',
  'm0112_remove_github_setup_checks.rs', 'm0113_pool_pack_lookups.rs',
  'm0114_github_skipped_reviews.rs', 'm0115_github_webhook_deliveries.rs',
  'm0116_drop_outbox_jobs.rs', 'm0117_github_workflow_run_retention_order.rs',
  'm0118_github_discussion_resolution_applied.rs', 'm0119_request_asks.rs',
  'm0121_request_links.rs', 'm0122_github_issue_imports.rs', 'm0123_reconcile_visibility_labels.rs',
  'm0124_native_request_asks.rs', 'm0125_github_issue_import_counts.rs',
  'm0126_cli_session_token_rotation.rs', 'm0127_open_audience_request_indexes.rs',
  'm0128_projection_trees.rs', 'm0129_merge_turn_leases.rs', 'm0130_request_pack_compaction.rs',
  'm0131_dependency_analysis_terminal_failures.rs', 'm0132_dependency_graphs.rs',
  'm0133_dependency_view_projections.rs', 'm0134_drop_legacy_dependency_check_tables.rs',
  'm0135_zones_and_views.rs', 'm0136_request_merged_onto_main.rs', 'm0137_native_vcs_zone_store.rs',
  'm0138_native_vcs_backend.rs', 'm0139_native_vcs_large_scale.rs', 'm0140_native_vcs_requests.rs',
  'm0141_native_vcs_github_export.rs', 'm0142_native_vcs_git_anchors.rs',
  'm0143_require_native_vcs.rs', 'm0144_drop_legacy_git_tables.rs',
  'm0145_drop_legacy_cleanup_tables.rs'
]);

const FIRST_DECLARED_MIGRATION = 158;
const mustDeclareCompatibility = (name) => Number(/^m(\d+)_/.exec(name)?.[1]) >= FIRST_DECLARED_MIGRATION
  && !/_(current_schema_baseline|bridged_ledger)\./.test(name);

function breaksTheRunningRelease(source) {
  const sql = String(source).replace(/REFERENCES\s+\w+\s*(\([^)]*\))?\s*ON\s+DELETE\s+(CASCADE|SET\s+NULL)/gi, '');
  const requiresNewValue = [...sql.matchAll(/ADD\s+COLUMN[^,;"]*/gi)]
    .some(([column]) => /NOT\s+NULL/i.test(column) && !/DEFAULT/i.test(column));
  return requiresNewValue
    || /drop|rename|truncate/i.test(sql)
    || /\b(DELETE|UPDATE|INSERT|TRIGGER|REVOKE|REFERENCES|ALTER\s+COLUMN|SET\s+NOT\s+NULL|ADD\s+(CONSTRAINT|CHECK|UNIQUE|PRIMARY|FOREIGN)|CREATE\s+UNIQUE)\b/i.test(sql);
}

function checkDeclaredCompatibility(name, source) {
  const declared = /^m\d+_(additive|breaking)_/.exec(name)?.[1];
  if (!declared) return `${name}: name new migrations mNNNN_additive_* when the running release keeps working on the new schema, or mNNNN_breaking_*`;
  if (declared === 'additive' && breaksTheRunningRelease(source)) return `${name}: this change can break the running release; name it mNNNN_breaking_*`;
  return null;
}

export function checkMigrationSources(sources, locked, previous = {}) {
  const errors = [];
  for (const [name, digest] of Object.entries(previous)) {
    if (!retiredLockEntries.has(name) && locked[name] !== digest) errors.push(`${name}: an existing migration lock cannot change or disappear; add a new migration`);
  }
  for (const [name, digest] of Object.entries(locked)) {
    if (retiredLockEntries.has(name)) errors.push(`${name}: retired migration lock entry must not reappear`);
    else if (!isDefinition(name) || !/^[a-f0-9]{64}$/.test(digest)) errors.push(`${name}: invalid migration lock entry`);
    else if (sources[name] === undefined) errors.push(`${name}: locked migration source is missing`);
    else if (migrationDigest(sources[name]) !== digest) errors.push(`${name}: migration definition changed; add a new migration`);
  }
  for (const name of Object.keys(sources)) {
    if (!(name in locked)) errors.push(`${name}: new migration needs a SHA-256 entry in ${lockPath}`);
    if (mustDeclareCompatibility(name)) {
      const error = checkDeclaredCompatibility(name, sources[name]);
      if (error) errors.push(error);
    }
  }
  return errors;
}

function git(...args) {
  return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
}

function mainBases() {
  const refs = git('for-each-ref', '--format=%(refname)', ...mainRefs).split('\n').filter((ref) => mainRefs.includes(ref));
  if (!refs.length) throw new Error('Cannot compare migration locks: fetch scope/main or origin/main first.');
  const bases = refs.flatMap((ref) => {
    try {
      return git('merge-base', '--all', 'HEAD', ref).split('\n');
    } catch (error) {
      if (error.status === 1) return [];
      throw error;
    }
  });
  if (!bases.length) throw new Error('Cannot compare migration locks: HEAD has no merge base with main. Fetch main and try again.');
  return [...new Set(bases)];
}

function previousLock(base) {
  if (!git('ls-tree', base, '--', lockPath)) return {};
  return JSON.parse(git('show', `${base}:${lockPath}`));
}

function main() {
  const sources = Object.fromEntries(readdirSync(directory).filter(isDefinition)
    .map((name) => [name, readFileSync(`${directory}/${name}`)]));
  const locked = JSON.parse(readFileSync(lockPath, 'utf8'));
  const errors = mainBases().flatMap((base) => checkMigrationSources(sources, locked, previousLock(base)));
  if (errors.length) throw new Error(`Migration sources are immutable:\n${[...new Set(errors)].join('\n')}`);
  process.stdout.write(`Verified ${Object.keys(sources).length} immutable migration definitions.\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
