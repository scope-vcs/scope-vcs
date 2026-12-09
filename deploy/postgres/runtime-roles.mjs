import { pathToFileURL } from 'node:url';

const names = (value) => value.trim().split(/\s+/).map((name) => `scope_${name}`);
export const mediaTables = names(`request_media_abandoned_objects request_media_attachments
  request_media_bindings request_media_cleanup_jobs request_media_derivatives
  request_media_manifest_chunks request_media_manifests request_media_orphan_cleanup_leases
  request_media_processing_jobs request_media_processing_objects request_media_retry_operations
  request_media_upload_parts`);
const repositoryTables = names(`file_changes git_compaction_jobs git_fetch_advertisements git_heads git_pool_packs
  git_segment_uploads live_files logical_commits merge_turn_leases merge_turn_waiters object_references
  orphan_object_jobs projection_files projection_read_models projection_trees
  repo_storage_cleanup_jobs repositories repository_first_push_tokens repository_git_push_tokens
  repository_history_entries repository_history_payloads repository_invites repository_invite_links
  repository_invite_emails repository_landing_files repository_members visibility_change_sets
  visibility_changes dependency_analysis_jobs dependency_graphs
  dependency_blob_extractions dependency_view_jobs
  github_connections github_required_checks github_pushes github_pull_requests
  github_workflow_runs github_workflow_run_reads github_run_import_counts
  github_run_imports github_issue_imports github_workflow_jobs github_workflow_job_logs github_workflow_job_reads github_workflow_job_log_reads
  github_webhook_deliveries
  vcs_delta_log vcs_git_anchors vcs_github_commits vcs_main_states vcs_manifest_chunks vcs_objects
  vcs_path_versions vcs_pending_slabs vcs_request_objects vcs_request_revisions vcs_slabs
  vcs_upload_tickets vcs_zone_frontiers vcs_zone_manifests`);
const collaborationTables = names(`request_discussion_read_states request_discussion_replies
  request_discussions request_events request_invitees request_links request_ratings request_revisions
  requests
  request_claims request_attention_states request_check_evaluations request_auto_merge_intents
  request_revision_context_receipts request_revision_diff_stats request_revision_diff_files
  github_check_runs github_check_refreshes github_accounts github_review_imports
  github_review_bots github_imported_comments github_review_bot_statuses github_skipped_reviews`);
const authTables = names(`auth_identities cli_browser_logins cli_device_logins cli_exchange_grants
  cli_session_retired_tokens cli_sessions clerk_user_deletions users`);
export const tables = [...mediaTables, ...repositoryTables, ...collaborationTables, ...authTables,
  'seaql_migrations'].sort();
const crud = ['SELECT', 'INSERT', 'UPDATE', 'DELETE'];
function policy(write, read = []) {
  return Object.fromEntries([
    ...write.map((table) => [table, crud]),
    ...read.map((table) => [table, ['SELECT']]),
    ['seaql_migrations', ['SELECT']],
  ]);
}
export const grants = {
  scope_api: policy([...repositoryTables, ...collaborationTables, ...authTables, ...mediaTables]),
  scope_media_api: { ...policy(names('request_media_upload_parts request_media_abandoned_objects'),
    [...names('request_media_bindings request_media_cleanup_jobs request_media_derivatives request_media_manifest_chunks request_media_manifests'),
      ...names('repositories repository_members requests request_invitees request_discussions')]),
    scope_request_media_attachments: ['SELECT', 'UPDATE'] },
  scope_media_worker: policy(mediaTables, names('repositories requests')),
};
export const retiredRoles = ['scope_run_worker'];
const literal = (value) => `'${value.replaceAll("'", "''")}'`;
const identifier = (value) => `"${value.replaceAll('"', '""')}"`;

const modes = new Set(['full', 'grants', 'roles']);

export function renderPolicy({ mode = 'full' } = {}) {
  if (!modes.has(mode)) throw new Error(`Unknown role policy mode: ${mode}`);
  const grantsOnly = mode === 'grants';
  const roles = Object.keys(grants);
  const allRoles = ['scope_migrator', ...roles];
  const sql = [`\\set ON_ERROR_STOP on`, 'BEGIN;', `SET LOCAL lock_timeout = '15s';`,
    `SET LOCAL statement_timeout = '120s';`,
    `SELECT pg_advisory_xact_lock(hashtextextended('scope:runtime-role-policy', 0));`,
    `DO $guard$ BEGIN
  IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname NOT LIKE 'pg_%'
      AND nspname NOT IN ('public', 'information_schema')) THEN
    RAISE EXCEPTION 'Role policy requires a dedicated database with only the public application schema';
  END IF;
  IF EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
      WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
      AND c.relname NOT IN (${tables.map(literal).join(', ')})) THEN
    RAISE EXCEPTION 'Unreviewed public relation: update the explicit role policy';
  END IF;
  IF EXISTS (SELECT 1 FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.member
      WHERE r.rolname IN (${allRoles.map(literal).join(', ')})
      AND NOT (r.rolname = 'scope_migrator' AND m.roleid = 'pg_signal_backend'::regrole)) THEN
    RAISE EXCEPTION 'Scope roles must have no memberships except migrator pg_signal_backend';
  END IF;
END $guard$;`];
  for (const role of grantsOnly ? [] : allRoles) {
    sql.push(`DO $role$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = ${literal(role)}) THEN
    CREATE ROLE ${role} LOGIN;
  END IF;
END $role$;`,
    `ALTER ROLE ${role} NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS ${role === 'scope_migrator' ? 'INHERIT' : 'NOINHERIT'};`,
    `ALTER ROLE ${role} SET search_path = public, pg_catalog;`);
  }
  if (!grantsOnly) sql.push('GRANT pg_signal_backend TO scope_migrator;');
  sql.push(`DO $attributes$ BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname IN (${roles.map(literal).join(', ')})
      AND (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)) THEN
    RAISE EXCEPTION 'Unsafe runtime role attributes require administrator bootstrap';
  END IF;
END $attributes$;`,
    `SELECT format('ALTER DATABASE %I OWNER TO scope_migrator', current_database()) \\gexec`,
    `SELECT format('REVOKE ALL ON DATABASE %I FROM PUBLIC, ${roles.join(', ')}', current_database()) \\gexec`,
    `SELECT format('GRANT CONNECT ON DATABASE %I TO ${roles.join(', ')}', current_database()) \\gexec`,
    'ALTER SCHEMA public OWNER TO scope_migrator;',
    `REVOKE ALL ON SCHEMA public FROM PUBLIC, ${roles.join(', ')};`,
    `GRANT USAGE ON SCHEMA public TO ${roles.join(', ')};`,
    `REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC, ${roles.join(', ')};`,
    `SELECT format('REVOKE ALL (%s) ON TABLE public.%I FROM PUBLIC, ${roles.join(', ')}',
      string_agg(quote_ident(a.attname), ', ' ORDER BY a.attnum), c.relname)
      FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
      WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
        AND a.attnum > 0 AND NOT a.attisdropped GROUP BY c.relname \\gexec`,
    `REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM PUBLIC, ${roles.join(', ')};`,
    `SELECT format('REVOKE ALL ON ROUTINE %s FROM PUBLIC, ${roles.join(', ')}', p.oid::regprocedure)
      FROM pg_proc p WHERE p.pronamespace = 'public'::regnamespace
      AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass
        AND d.objid = p.oid AND d.deptype = 'e') \\gexec`,
    `SELECT format('ALTER TABLE public.%I OWNER TO scope_migrator', relname)
      FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p')
        AND relowner <> 'scope_migrator'::regrole ORDER BY relname \\gexec`,
    `SELECT format('ALTER SEQUENCE public.%I OWNER TO scope_migrator', relname)
      FROM pg_class WHERE relnamespace = 'public'::regnamespace AND relkind = 'S'
        AND relowner <> 'scope_migrator'::regrole ORDER BY relname \\gexec`,
    `SELECT format('ALTER ROUTINE %s OWNER TO scope_migrator', p.oid::regprocedure)
      FROM pg_proc p WHERE p.pronamespace = 'public'::regnamespace
      AND p.proowner <> 'scope_migrator'::regrole
      AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass
        AND d.objid = p.oid AND d.deptype = 'e') ORDER BY p.oid::regprocedure::text \\gexec`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator REVOKE ALL ON TABLES FROM PUBLIC, ${roles.join(', ')};`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator REVOKE ALL ON SEQUENCES FROM PUBLIC, ${roles.join(', ')};`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator REVOKE ALL ON FUNCTIONS FROM PUBLIC, ${roles.join(', ')};`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator IN SCHEMA public REVOKE ALL ON TABLES FROM PUBLIC, ${roles.join(', ')};`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator IN SCHEMA public REVOKE ALL ON SEQUENCES FROM PUBLIC, ${roles.join(', ')};`,
    `ALTER DEFAULT PRIVILEGES FOR ROLE scope_migrator IN SCHEMA public REVOKE ALL ON FUNCTIONS FROM PUBLIC, ${roles.join(', ')};`);
  sql.push(`DO $retire$
DECLARE retired text;
BEGIN
  FOREACH retired IN ARRAY ARRAY[${retiredRoles.map(literal).join(', ')}]::text[] LOOP
    CONTINUE WHEN NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = retired);
    EXECUTE format('REVOKE ALL ON DATABASE %I FROM %I', current_database(), retired);
    EXECUTE format('REVOKE ALL ON SCHEMA public FROM %I', retired);
    EXECUTE format('REVOKE ALL ON ALL TABLES IN SCHEMA public FROM %I', retired);
    EXECUTE format('REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM %I', retired);
    PERFORM pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = retired;${grantsOnly ? '' : `
    EXECUTE format('DROP OWNED BY %I', retired);
    EXECUTE format('DROP ROLE %I', retired);`}
  END LOOP;
END $retire$;`);
  if (mode !== 'roles') {
    for (const [role, policy] of Object.entries(grants)) {
      for (const [table, privileges] of Object.entries(policy)) {
        sql.push(`GRANT ${privileges.join(', ')} ON TABLE public.${identifier(table)} TO ${role};`);
      }
    }
  }
  sql.push('COMMIT;');
  return `${sql.join('\n')}\n`;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const flags = { '--grants-only': 'grants', '--roles-only': 'roles' };
  const args = process.argv.slice(2);
  if (args.length > 1 || args.some((arg) => !(arg in flags))) throw new Error('Usage: runtime-roles.mjs [--grants-only | --roles-only]');
  process.stdout.write(renderPolicy({ mode: flags[args[0]] ?? 'full' }));
}
