SELECT pg_advisory_xact_lock(hashtextextended('scope:metadata-extension:pg_trgm', 0));
CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;

CREATE FUNCTION scope_reject_request_media_manifest_mutation() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
                BEGIN
                    RAISE EXCEPTION 'completed request media manifests are immutable';
                END;
                $$;

CREATE TABLE scope_auth_identities (
    provider character varying NOT NULL,
    subject character varying NOT NULL,
    user_id character varying NOT NULL
);

CREATE TABLE scope_clerk_user_deletions (
    clerk_user_id character varying NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    claim_token character varying,
    claim_expires_at_unix bigint,
    last_error text,
    created_at_unix bigint NOT NULL,
    completed_at_unix bigint,
    CONSTRAINT scope_clerk_user_deletion_values CHECK (((length(btrim((clerk_user_id)::text)) > 0) AND (attempts >= 0) AND (next_attempt_at_unix >= 0) AND ((claim_token IS NULL) = (claim_expires_at_unix IS NULL)) AND ((completed_at_unix IS NULL) OR ((completed_at_unix >= 0) AND (claim_token IS NULL))) AND ((last_error IS NULL) OR ((octet_length(last_error) >= 1) AND (octet_length(last_error) <= 8192))) AND (created_at_unix >= 0)))
);

CREATE TABLE scope_cli_browser_logins (
    request_id character varying NOT NULL,
    request_secret_hash character varying NOT NULL,
    callback_url text NOT NULL,
    callback_code_hash character varying,
    created_at_unix bigint NOT NULL,
    expires_at_unix bigint NOT NULL,
    completed_user_id character varying,
    completed_at_unix bigint,
    consumed_at_unix bigint
);

CREATE TABLE scope_cli_device_logins (
    device_code_hash character varying NOT NULL,
    user_code_hash character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    expires_at_unix bigint NOT NULL,
    completed_user_id character varying,
    completed_at_unix bigint,
    consumed_at_unix bigint
);

CREATE TABLE scope_cli_exchange_grants (
    grant_hash character varying NOT NULL,
    user_id character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    expires_at_unix bigint NOT NULL,
    consumed_at_unix bigint
);

CREATE TABLE scope_cli_session_retired_tokens (
    token_hash character varying NOT NULL,
    session_id character varying NOT NULL,
    retired_at_unix bigint NOT NULL
);

CREATE TABLE scope_cli_sessions (
    id character varying NOT NULL,
    token_hash character varying NOT NULL,
    user_id character varying NOT NULL,
    label character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    last_used_at_unix bigint,
    expires_at_unix bigint NOT NULL,
    revoked_at_unix bigint,
    token_issued_at_unix bigint NOT NULL
);

CREATE TABLE scope_dependency_analysis_jobs (
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    repo_version bigint NOT NULL,
    head_oid text NOT NULL,
    analyzer_version text NOT NULL,
    attempts integer NOT NULL,
    next_run_at_unix bigint NOT NULL,
    lease_generation text,
    lease_owner text,
    lease_expires_at_unix bigint,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    traceparent text,
    terminal_failure boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_dependency_analysis_jobs_values CHECK (((length(btrim(incarnation_id)) > 0) AND (repo_version > 0) AND (length(btrim(head_oid)) > 0) AND ((length(btrim(analyzer_version)) >= 1) AND (length(btrim(analyzer_version)) <= 200)) AND (attempts >= 0) AND (next_run_at_unix >= 0) AND ((lease_generation IS NULL) = (lease_owner IS NULL)) AND ((lease_generation IS NULL) = (lease_expires_at_unix IS NULL)) AND ((lease_generation IS NULL) OR (length(btrim(lease_generation)) > 0)) AND ((lease_owner IS NULL) OR (length(btrim(lease_owner)) > 0)) AND ((lease_expires_at_unix IS NULL) OR (lease_expires_at_unix >= 0)) AND ((last_error IS NULL) OR ((length(last_error) >= 1) AND (length(last_error) <= 2000))) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix) AND ((NOT terminal_failure) OR ((last_error IS NOT NULL) AND (lease_generation IS NULL)))))
);

CREATE TABLE scope_dependency_blob_extractions (
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    blob_oid text NOT NULL,
    extractor_version text NOT NULL,
    extraction jsonb NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_dependency_blob_extractions_values CHECK (((length(btrim(incarnation_id)) > 0) AND (length(btrim(blob_oid)) > 0) AND (length(btrim(extractor_version)) > 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_dependency_graphs (
    repo_id text NOT NULL,
    view_id text NOT NULL,
    view_manifest_hash text NOT NULL,
    extractor_versions_key text NOT NULL,
    incarnation_id text NOT NULL,
    repo_version bigint NOT NULL,
    head_oid text NOT NULL,
    codec_version smallint NOT NULL,
    graph_bytes bytea NOT NULL,
    updated_at_unix bigint NOT NULL,
    analyzer_version text DEFAULT ''::text NOT NULL,
    unsupported boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_dependency_graphs_values CHECK (((length(btrim(view_id)) > 0) AND (length(btrim(view_manifest_hash)) > 0) AND (length(btrim(extractor_versions_key)) > 0) AND (length(btrim(incarnation_id)) > 0) AND (repo_version > 0) AND (length(btrim(head_oid)) > 0) AND (codec_version > 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_dependency_view_jobs (
    repo_id text NOT NULL,
    view_id text NOT NULL,
    incarnation_id text NOT NULL,
    repo_version bigint NOT NULL,
    head_oid text NOT NULL,
    view_manifest_hash text NOT NULL,
    extractor_versions_key text NOT NULL,
    status text NOT NULL,
    last_error text,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_dependency_view_jobs_error CHECK (((status = ANY (ARRAY['failed'::text, 'terminal_failure'::text])) = ((last_error IS NOT NULL) AND (length(btrim(last_error)) > 0)))),
    CONSTRAINT scope_dependency_view_jobs_status CHECK ((status = ANY (ARRAY['pending'::text, 'ready'::text, 'failed'::text, 'terminal_failure'::text, 'unsupported'::text]))),
    CONSTRAINT scope_dependency_view_jobs_values CHECK (((length(btrim(view_id)) > 0) AND (length(btrim(incarnation_id)) > 0) AND (repo_version > 0) AND (length(btrim(head_oid)) > 0) AND (length(btrim(view_manifest_hash)) > 0) AND (length(btrim(extractor_versions_key)) > 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_github_accounts (
    github_user_id bigint NOT NULL,
    login text NOT NULL,
    account_type character varying NOT NULL,
    avatar_url text,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_account_values CHECK (((github_user_id > 0) AND (length(btrim(login)) > 0) AND ((account_type)::text = ANY ((ARRAY['User'::character varying, 'Bot'::character varying, 'Organization'::character varying])::text[])) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_github_check_refreshes (
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    commit_oid character varying NOT NULL,
    next_read_at_unix bigint NOT NULL,
    started_reads bigint NOT NULL,
    applied_read bigint NOT NULL,
    applied_read_started_at_unix bigint,
    CONSTRAINT scope_github_check_refresh_values CHECK (((github_repository_id > 0) AND (length((commit_oid)::text) = 40) AND (next_read_at_unix >= 0) AND (applied_read >= 0) AND (started_reads >= applied_read) AND ((applied_read = 0) = (applied_read_started_at_unix IS NULL))))
);

CREATE TABLE scope_github_check_runs (
    github_check_run_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    commit_oid character varying NOT NULL,
    name text NOT NULL,
    status character varying NOT NULL,
    conclusion character varying,
    details_url text,
    updated_at_unix bigint NOT NULL,
    github_repository_id bigint NOT NULL,
    check_suite_id bigint,
    CONSTRAINT scope_github_check_run_repository CHECK ((github_repository_id > 0)),
    CONSTRAINT scope_github_check_run_suite CHECK (((check_suite_id IS NULL) OR (check_suite_id > 0))),
    CONSTRAINT scope_github_check_run_values CHECK (((github_check_run_id > 0) AND (length((commit_oid)::text) = 40) AND (length(btrim(name)) > 0) AND ((status)::text = ANY (ARRAY[('queued'::character varying)::text, ('in_progress'::character varying)::text, ('completed'::character varying)::text, ('waiting'::character varying)::text, ('requested'::character varying)::text, ('pending'::character varying)::text])) AND ((conclusion)::text = ANY (ARRAY[('success'::character varying)::text, ('neutral'::character varying)::text, ('skipped'::character varying)::text, ('failure'::character varying)::text, ('cancelled'::character varying)::text, ('timed_out'::character varying)::text, ('action_required'::character varying)::text, ('stale'::character varying)::text, ('startup_failure'::character varying)::text])) AND (((status)::text = 'completed'::text) = (conclusion IS NOT NULL)) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_github_connections (
    repo_id character varying NOT NULL,
    installation_id bigint NOT NULL,
    github_repository_id bigint NOT NULL,
    github_full_name character varying NOT NULL,
    connected_by_user_id character varying,
    connected_at_unix bigint NOT NULL,
    status character varying NOT NULL,
    disconnect_reason character varying,
    disconnected_at_unix bigint,
    github_visibility character varying DEFAULT 'Private'::character varying NOT NULL,
    publishes_main boolean DEFAULT false NOT NULL,
    open_review_bot_pull_requests boolean DEFAULT false NOT NULL,
    review_request_comment text,
    link_id character varying DEFAULT (gen_random_uuid())::text NOT NULL,
    CONSTRAINT scope_github_connection_main_publication CHECK (((NOT publishes_main) OR ((status)::text = 'Connected'::text))),
    CONSTRAINT scope_github_connection_review_request_comment CHECK (((review_request_comment IS NULL) OR ((length(btrim(review_request_comment)) > 0) AND (char_length(review_request_comment) <= 500)))),
    CONSTRAINT scope_github_connection_values CHECK (((installation_id > 0) AND (github_repository_id > 0) AND (length(btrim((github_full_name)::text)) > 0) AND (connected_at_unix >= 0) AND ((status)::text = ANY (ARRAY[('Connected'::character varying)::text, ('Disconnected'::character varying)::text])) AND (((status)::text = 'Connected'::text) = (disconnect_reason IS NULL)) AND ((disconnect_reason IS NULL) = (disconnected_at_unix IS NULL)) AND ((disconnect_reason IS NULL) OR ((disconnect_reason)::text = ANY (ARRAY[('AppUninstalled'::character varying)::text, ('InstallationSuspended'::character varying)::text, ('RepositoryRemoved'::character varying)::text]))) AND ((disconnected_at_unix IS NULL) OR (disconnected_at_unix >= connected_at_unix)))),
    CONSTRAINT scope_github_connection_visibility CHECK (((github_visibility)::text = ANY (ARRAY[('Private'::character varying)::text, ('PublicUnacknowledged'::character varying)::text, ('PublicAcknowledged'::character varying)::text])))
);

CREATE TABLE scope_github_imported_comments (
    request_id character varying NOT NULL,
    client_id character varying NOT NULL,
    CONSTRAINT scope_github_imported_comment_values CHECK ((length(btrim((client_id)::text)) > 0))
);

CREATE TABLE scope_github_issue_imports (
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    view_id character varying NOT NULL,
    state character varying NOT NULL,
    attempts integer NOT NULL,
    imported_count integer NOT NULL,
    already_imported_count integer NOT NULL,
    last_error text,
    next_attempt_at_unix bigint NOT NULL,
    lease_until_unix bigint,
    claim_token character varying,
    queued_at_unix bigint NOT NULL,
    finished_at_unix bigint,
    skipped_count integer NOT NULL,
    first_ask_number bigint NOT NULL,
    CONSTRAINT scope_github_issue_import_values CHECK (((github_repository_id > 0) AND (length((view_id)::text) > 0) AND ((state)::text = ANY ((ARRAY['queued'::character varying, 'running'::character varying, 'succeeded'::character varying, 'failed'::character varying])::text[])) AND (((state)::text = 'running'::text) = (lease_until_unix IS NOT NULL)) AND (((state)::text = 'running'::text) = (claim_token IS NOT NULL)) AND (((state)::text = ANY ((ARRAY['succeeded'::character varying, 'failed'::character varying])::text[])) = (finished_at_unix IS NOT NULL)) AND (((state)::text <> 'failed'::text) OR (last_error IS NOT NULL)) AND (((state)::text <> 'succeeded'::text) OR (last_error IS NULL)) AND (attempts >= 0) AND (imported_count >= 0) AND (already_imported_count >= 0) AND (skipped_count >= 0) AND (first_ask_number > 0) AND (next_attempt_at_unix >= 0) AND (queued_at_unix >= 0) AND ((finished_at_unix IS NULL) OR (finished_at_unix >= queued_at_unix))))
);

CREATE TABLE scope_github_pull_requests (
    request_id character varying NOT NULL,
    repo_id character varying NOT NULL,
    installation_id bigint NOT NULL,
    github_repository_id bigint NOT NULL,
    github_full_name character varying NOT NULL,
    intent character varying NOT NULL,
    intent_base character varying,
    intent_head_oid character varying,
    intent_sequence bigint NOT NULL,
    number bigint,
    url text,
    base character varying,
    state character varying,
    commented_head_oid character varying,
    written_text_sha256 character varying,
    job_state character varying NOT NULL,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    lease_until_unix bigint,
    claim_token character varying,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    review_bots_due_at_unix bigint DEFAULT 0 NOT NULL,
    commented_at_unix bigint,
    merge_commit_oid character varying,
    merged_head_oid character varying,
    CONSTRAINT scope_github_pull_request_merge CHECK ((((NOT ((state)::text IS DISTINCT FROM 'merged'::text)) = (merge_commit_oid IS NOT NULL)) AND ((NOT ((state)::text IS DISTINCT FROM 'merged'::text)) = (merged_head_oid IS NOT NULL)) AND ((merge_commit_oid IS NULL) OR (length((merge_commit_oid)::text) > 0)) AND ((merged_head_oid IS NULL) OR (length((merged_head_oid)::text) > 0)))),
    CONSTRAINT scope_github_pull_request_review_bots_due CHECK ((review_bots_due_at_unix >= 0)),
    CONSTRAINT scope_github_pull_request_review_request CHECK ((((commented_head_oid IS NULL) AND (commented_at_unix IS NULL)) OR ((commented_head_oid IS NOT NULL) AND (commented_at_unix >= 0)))),
    CONSTRAINT scope_github_pull_request_values CHECK (((installation_id > 0) AND (github_repository_id > 0) AND (length(btrim((github_full_name)::text)) > 0) AND ((intent)::text = ANY ((ARRAY['open'::character varying, 'close'::character varying])::text[])) AND (((intent)::text = 'open'::text) = (intent_base IS NOT NULL)) AND (((intent)::text = 'open'::text) = (intent_head_oid IS NOT NULL)) AND (intent_sequence > 0) AND ((number IS NULL) = (url IS NULL)) AND ((number IS NULL) = (base IS NULL)) AND ((number IS NULL) = (state IS NULL)) AND ((number IS NULL) OR (number > 0)) AND ((state IS NULL) OR ((state)::text = ANY ((ARRAY['open'::character varying, 'closed'::character varying, 'closed_on_github'::character varying, 'merged'::character varying])::text[]))) AND ((job_state)::text = ANY ((ARRAY['queued'::character varying, 'running'::character varying, 'done'::character varying, 'failed'::character varying])::text[])) AND (((job_state)::text = 'running'::text) = (lease_until_unix IS NOT NULL)) AND (((job_state)::text = 'running'::text) = (claim_token IS NOT NULL)) AND (((job_state)::text <> 'failed'::text) OR (last_error IS NOT NULL)) AND (attempts >= 0) AND (next_attempt_at_unix >= 0) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix))),
    CONSTRAINT scope_github_pull_request_written_text CHECK (((written_text_sha256 IS NULL) OR ((number IS NOT NULL) AND (length((written_text_sha256)::text) = 64))))
);

CREATE TABLE scope_github_pushes (
    id character varying NOT NULL,
    repo_id character varying NOT NULL,
    request_id character varying,
    ref character varying NOT NULL,
    sequence bigint NOT NULL,
    installation_id bigint NOT NULL,
    github_repository_id bigint NOT NULL,
    github_full_name character varying NOT NULL,
    target_oid character varying,
    kind character varying NOT NULL,
    state character varying NOT NULL,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    lease_until_unix bigint,
    claim_token character varying,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_push_values CHECK (((((request_id IS NOT NULL) AND ((ref)::text = ('refs/heads/scope/requests/'::text || (request_id)::text))) OR ((request_id IS NULL) AND ((ref)::text = 'refs/heads/main'::text))) AND (((ref)::text <> 'refs/heads/main'::text) OR ((kind)::text = 'push'::text)) AND (sequence > 0) AND (installation_id > 0) AND (github_repository_id > 0) AND (length(btrim((github_full_name)::text)) > 0) AND ((kind)::text = ANY ((ARRAY['push'::character varying, 'delete'::character varying])::text[])) AND (((kind)::text = 'push'::text) = (target_oid IS NOT NULL)) AND ((target_oid IS NULL) OR (length((target_oid)::text) = 40)) AND ((state)::text = ANY ((ARRAY['queued'::character varying, 'running'::character varying, 'succeeded'::character varying, 'failed'::character varying])::text[])) AND (((state)::text = 'running'::text) = (lease_until_unix IS NOT NULL)) AND (((state)::text = 'running'::text) = (claim_token IS NOT NULL)) AND (((state)::text <> 'failed'::text) OR (last_error IS NOT NULL)) AND (attempts >= 0) AND (next_attempt_at_unix >= 0) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix)))
);

CREATE TABLE scope_github_required_checks (
    repo_id character varying NOT NULL,
    name text NOT NULL,
    "position" integer NOT NULL,
    CONSTRAINT scope_github_required_check_values CHECK (((length(btrim(name)) > 0) AND (name = btrim(name)) AND (char_length(name) <= 255) AND ("position" >= 0)))
);

CREATE TABLE scope_github_review_bot_statuses (
    request_id character varying NOT NULL,
    login text NOT NULL,
    head_oid character varying NOT NULL,
    state character varying NOT NULL,
    updated_at_unix bigint NOT NULL,
    github_repository_id bigint NOT NULL,
    pull_number bigint NOT NULL,
    CONSTRAINT scope_github_review_bot_status_carrier CHECK (((github_repository_id > 0) AND (pull_number > 0))),
    CONSTRAINT scope_github_review_bot_status_values CHECK (((length(btrim(login)) > 0) AND (length(btrim((head_oid)::text)) > 0) AND ((state)::text = ANY ((ARRAY['not_started'::character varying, 'working'::character varying, 'commented'::character varying, 'clear'::character varying, 'timed_out'::character varying])::text[])) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_github_review_bots (
    repo_id character varying NOT NULL,
    "position" integer NOT NULL,
    login text NOT NULL,
    required boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_github_review_bot_values CHECK ((("position" >= 0) AND (length(btrim(login)) > 0) AND (login = btrim(login)) AND (char_length(login) <= 44) AND ("right"(login, 5) = '[bot]'::text)))
);

CREATE TABLE scope_github_review_imports (
    request_id character varying NOT NULL,
    subject character varying NOT NULL,
    github_subject_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    pull_number bigint NOT NULL,
    github_link_id character varying NOT NULL,
    github_thread_node_id character varying,
    thread_resolved boolean,
    github_actor_id bigint,
    claim_token character varying,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint,
    last_error text,
    CONSTRAINT scope_github_review_import_values CHECK (((github_subject_id > 0) AND (github_repository_id > 0) AND (pull_number > 0) AND (attempts >= 0) AND ((next_attempt_at_unix >= 0) OR (last_error IS NOT NULL)) AND ((last_error IS NULL) OR (length(btrim(last_error)) > 0)) AND ((((subject)::text = ANY ((ARRAY['review'::character varying, 'reply'::character varying])::text[])) AND (github_thread_node_id IS NULL) AND (thread_resolved IS NULL) AND (github_actor_id IS NULL)) OR (((subject)::text = 'thread'::text) AND (length(btrim((github_thread_node_id)::text)) > 0) AND (thread_resolved IS NOT NULL) AND (github_actor_id IS NOT NULL)))))
);

CREATE TABLE scope_github_run_import_counts (
    repo_id character varying NOT NULL,
    run_count integer NOT NULL,
    CONSTRAINT scope_github_run_import_count_values CHECK (((run_count >= 0) AND (run_count <= 1000)))
);

CREATE TABLE scope_github_run_imports (
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    run_count integer NOT NULL,
    state character varying NOT NULL,
    attempts integer NOT NULL,
    imported_count integer NOT NULL,
    last_error text,
    next_attempt_at_unix bigint NOT NULL,
    lease_until_unix bigint,
    claim_token character varying,
    queued_at_unix bigint NOT NULL,
    finished_at_unix bigint,
    CONSTRAINT scope_github_run_import_values CHECK (((github_repository_id > 0) AND ((run_count >= 1) AND (run_count <= 1000)) AND ((state)::text = ANY (ARRAY[('queued'::character varying)::text, ('running'::character varying)::text, ('succeeded'::character varying)::text, ('failed'::character varying)::text])) AND (((state)::text = 'running'::text) = (lease_until_unix IS NOT NULL)) AND (((state)::text = 'running'::text) = (claim_token IS NOT NULL)) AND (((state)::text = ANY (ARRAY[('succeeded'::character varying)::text, ('failed'::character varying)::text])) = (finished_at_unix IS NOT NULL)) AND (((state)::text <> 'failed'::text) OR (last_error IS NOT NULL)) AND (((state)::text <> 'succeeded'::text) OR (last_error IS NULL)) AND (attempts >= 0) AND ((imported_count >= 0) AND (imported_count <= run_count)) AND (next_attempt_at_unix >= 0) AND (queued_at_unix >= 0) AND ((finished_at_unix IS NULL) OR (finished_at_unix >= queued_at_unix))))
);

CREATE TABLE scope_github_skipped_reviews (
    request_id character varying NOT NULL,
    review_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    pull_number bigint NOT NULL,
    github_user_id bigint NOT NULL,
    skipped_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_skipped_review_values CHECK (((review_id > 0) AND (github_repository_id > 0) AND (pull_number > 0) AND (skipped_at_unix >= 0)))
);

CREATE TABLE scope_github_webhook_deliveries (
    delivery_id character varying NOT NULL,
    event character varying NOT NULL,
    payload bytea NOT NULL,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    received_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_webhook_delivery_values CHECK ((((delivery_id)::text <> ''::text) AND ((event)::text <> ''::text) AND (attempts >= 0) AND (next_attempt_at_unix >= 0) AND (received_at_unix >= 0)))
);

CREATE TABLE scope_github_workflow_job_log_reads (
    github_job_id bigint NOT NULL,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint CONSTRAINT scope_github_workflow_job_log_rea_next_attempt_at_unix_not_null NOT NULL,
    CONSTRAINT scope_github_workflow_job_log_read_values CHECK (((attempts >= 0) AND (next_attempt_at_unix >= 0)))
);

CREATE TABLE scope_github_workflow_job_logs (
    github_job_id bigint NOT NULL,
    log_text text,
    truncated boolean NOT NULL,
    stored_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_workflow_job_log_values CHECK (((stored_at_unix >= 0) AND ((log_text IS NOT NULL) OR (NOT truncated))))
);

CREATE TABLE scope_github_workflow_job_reads (
    read_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    github_run_id bigint NOT NULL,
    attempts integer NOT NULL,
    generation bigint NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_workflow_job_read_values CHECK (((github_repository_id > 0) AND (github_run_id > 0) AND (attempts >= 0) AND (generation >= 0) AND (next_attempt_at_unix >= 0)))
);

ALTER TABLE scope_github_workflow_job_reads ALTER COLUMN read_id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME scope_github_workflow_job_reads_read_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE scope_github_workflow_jobs (
    github_job_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    github_run_id bigint NOT NULL,
    run_attempt integer NOT NULL,
    name text NOT NULL,
    status character varying NOT NULL,
    conclusion character varying,
    started_at_unix bigint,
    completed_at_unix bigint,
    html_url text NOT NULL,
    steps jsonb NOT NULL,
    stage smallint NOT NULL,
    steps_completed integer NOT NULL,
    steps_started integer NOT NULL,
    CONSTRAINT scope_github_workflow_job_values CHECK (((github_job_id > 0) AND (github_repository_id > 0) AND (github_run_id > 0) AND (run_attempt > 0) AND (length(btrim(name)) > 0) AND ((status)::text = ANY (ARRAY[('queued'::character varying)::text, ('in_progress'::character varying)::text, ('completed'::character varying)::text, ('waiting'::character varying)::text, ('requested'::character varying)::text, ('pending'::character varying)::text])) AND ((conclusion)::text = ANY (ARRAY[('success'::character varying)::text, ('neutral'::character varying)::text, ('skipped'::character varying)::text, ('failure'::character varying)::text, ('cancelled'::character varying)::text, ('timed_out'::character varying)::text, ('action_required'::character varying)::text, ('stale'::character varying)::text, ('startup_failure'::character varying)::text])) AND (((status)::text = 'completed'::text) = (conclusion IS NOT NULL)) AND ((started_at_unix IS NULL) OR (started_at_unix >= 0)) AND ((completed_at_unix IS NULL) OR (completed_at_unix >= 0)) AND (jsonb_typeof(steps) = 'array'::text) AND (stage = ANY (ARRAY[0, 1, 2])) AND ((stage = 2) = ((status)::text = 'completed'::text)) AND (steps_completed >= 0) AND (steps_started >= steps_completed)))
);

CREATE TABLE scope_github_workflow_run_reads (
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    github_run_id bigint NOT NULL,
    attempts integer NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    CONSTRAINT scope_github_workflow_run_read_values CHECK (((github_repository_id > 0) AND (github_run_id > 0) AND (attempts >= 0) AND (next_attempt_at_unix >= 0)))
);

CREATE TABLE scope_github_workflow_runs (
    github_run_id bigint NOT NULL,
    repo_id character varying NOT NULL,
    github_repository_id bigint NOT NULL,
    workflow_name text NOT NULL,
    head_branch text,
    head_oid character varying NOT NULL,
    event character varying NOT NULL,
    status character varying NOT NULL,
    conclusion character varying,
    html_url text NOT NULL,
    check_suite_id bigint,
    run_started_at_unix bigint,
    run_attempt integer NOT NULL,
    stage smallint NOT NULL,
    github_updated_at_unix bigint NOT NULL,
    jobs_read_attempt integer,
    jobs_read_at_unix bigint,
    request_id text,
    CONSTRAINT scope_github_workflow_run_jobs_read CHECK ((((jobs_read_attempt IS NULL) = (jobs_read_at_unix IS NULL)) AND ((jobs_read_attempt IS NULL) OR (jobs_read_attempt > 0)) AND ((jobs_read_at_unix IS NULL) OR (jobs_read_at_unix >= 0)))),
    CONSTRAINT scope_github_workflow_run_values CHECK (((github_run_id > 0) AND (github_repository_id > 0) AND (length(btrim(workflow_name)) > 0) AND (length((head_oid)::text) = 40) AND (length(btrim((event)::text)) > 0) AND ((status)::text = ANY (ARRAY[('queued'::character varying)::text, ('in_progress'::character varying)::text, ('completed'::character varying)::text, ('waiting'::character varying)::text, ('requested'::character varying)::text, ('pending'::character varying)::text])) AND ((conclusion)::text = ANY (ARRAY[('success'::character varying)::text, ('neutral'::character varying)::text, ('skipped'::character varying)::text, ('failure'::character varying)::text, ('cancelled'::character varying)::text, ('timed_out'::character varying)::text, ('action_required'::character varying)::text, ('stale'::character varying)::text, ('startup_failure'::character varying)::text])) AND (((status)::text = 'completed'::text) = (conclusion IS NOT NULL)) AND ((check_suite_id IS NULL) OR (check_suite_id > 0)) AND ((run_started_at_unix IS NULL) OR (run_started_at_unix >= 0)) AND (run_attempt > 0) AND (stage = ANY (ARRAY[0, 1, 2])) AND ((stage = 2) = ((status)::text = 'completed'::text)) AND (github_updated_at_unix >= 0)))
);

CREATE TABLE scope_repositories (
    id character varying NOT NULL,
    owner_handle character varying NOT NULL,
    name character varying NOT NULL,
    owner_user_id character varying NOT NULL,
    publication_state character varying NOT NULL,
    change_version bigint NOT NULL,
    repo_config jsonb NOT NULL,
    policy jsonb NOT NULL,
    incarnation_id text NOT NULL,
    description text,
    website_url text,
    content_version bigint NOT NULL,
    vcs_backend text DEFAULT 'native'::text NOT NULL,
    CONSTRAINT scope_repositories_content_version_bounds CHECK (((content_version >= 0) AND (content_version <= change_version))),
    CONSTRAINT scope_repositories_nonnegative_version CHECK ((change_version >= 0)),
    CONSTRAINT scope_repositories_vcs_backend CHECK ((vcs_backend = 'native'::text)),
    CONSTRAINT scope_repository_incarnation_nonempty CHECK ((length(btrim(incarnation_id)) > 0))
);

CREATE TABLE scope_repository_invite_emails (
    id character varying NOT NULL,
    invite_id character varying,
    requested_by_user_id character varying NOT NULL,
    state character varying NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    claim_token character varying,
    claim_expires_at_unix bigint,
    provider_message_id character varying,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_repository_invite_email_values CHECK (((length(btrim((id)::text)) > 0) AND ((state)::text = ANY (ARRAY[('Queued'::character varying)::text, ('Sent'::character varying)::text, ('Failed'::character varying)::text])) AND (attempts >= 0) AND (next_attempt_at_unix >= 0) AND ((claim_token IS NULL) = (claim_expires_at_unix IS NULL)) AND (((state)::text = 'Queued'::text) OR (claim_token IS NULL)) AND ((last_error IS NULL) OR ((octet_length(last_error) >= 1) AND (octet_length(last_error) <= 8192))) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix)))
);

CREATE TABLE scope_repository_invite_links (
    token_hash character varying NOT NULL,
    invite_id character varying NOT NULL,
    CONSTRAINT scope_repository_invite_link_values CHECK ((length(btrim((token_hash)::text)) > 0))
);

CREATE TABLE scope_repository_invites (
    id character varying NOT NULL,
    repo_id character varying NOT NULL,
    invited_email character varying NOT NULL,
    invited_email_normalized character varying NOT NULL,
    permissions jsonb NOT NULL,
    invited_by_user_id character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    expires_at_unix bigint NOT NULL,
    accepted_by_user_id character varying,
    accepted_at_unix bigint,
    revoked_at_unix bigint,
    CONSTRAINT scope_repository_invite_times CHECK (((created_at_unix >= 0) AND (updated_at_unix >= 0) AND (expires_at_unix >= 0) AND ((accepted_at_unix IS NULL) OR (accepted_at_unix >= 0)) AND ((revoked_at_unix IS NULL) OR (revoked_at_unix >= 0))))
);

CREATE TABLE scope_repository_members (
    repo_id character varying NOT NULL,
    user_id character varying NOT NULL,
    permissions jsonb NOT NULL,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_repository_member_times CHECK (((created_at_unix >= 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_request_attention_states (
    request_id character varying NOT NULL,
    user_id character varying NOT NULL,
    state character varying NOT NULL,
    reason character varying NOT NULL,
    through_activity_version bigint CONSTRAINT scope_request_attention_state_through_activity_version_not_null NOT NULL,
    snoozed_until_unix bigint,
    updated_at_unix bigint NOT NULL,
    revision bigint NOT NULL,
    CONSTRAINT scope_request_attention_states_revision_check CHECK ((revision >= 1)),
    CONSTRAINT scope_request_attention_values CHECK ((((state)::text = ANY (ARRAY[('active'::character varying)::text, ('waiting'::character varying)::text, ('snoozed'::character varying)::text, ('settled'::character varying)::text])) AND ((reason)::text = ANY (ARRAY[('claimed'::character varying)::text, ('new_activity'::character varying)::text, ('restored'::character varying)::text, ('waiting'::character varying)::text, ('snoozed'::character varying)::text, ('settled'::character varying)::text])) AND (through_activity_version >= 0) AND (updated_at_unix >= 0) AND (((state)::text = 'snoozed'::text) = (snoozed_until_unix IS NOT NULL)) AND ((snoozed_until_unix IS NULL) OR (snoozed_until_unix > updated_at_unix))))
);

CREATE TABLE scope_request_auto_merge_intents (
    id character varying NOT NULL,
    repo_id character varying NOT NULL,
    repository_incarnation_id text CONSTRAINT scope_request_auto_merge_int_repository_incarnation_id_not_null NOT NULL,
    request_id character varying NOT NULL,
    revision_id character varying NOT NULL,
    head_oid character varying NOT NULL,
    actor_user_id character varying NOT NULL,
    status character varying NOT NULL,
    reason character varying,
    created_position bigint NOT NULL,
    claim_token character varying,
    claim_expires_at_unix bigint,
    attempt integer DEFAULT 0 NOT NULL,
    next_attempt_at_unix bigint NOT NULL,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_auto_merge_values CHECK (((length(btrim((id)::text)) > 0) AND (length(btrim((repo_id)::text)) > 0) AND (length(btrim(repository_incarnation_id)) > 0) AND (length(btrim((request_id)::text)) > 0) AND (length(btrim((revision_id)::text)) > 0) AND (length((head_oid)::text) = 40) AND (length(btrim((actor_user_id)::text)) > 0) AND ((status)::text = ANY ((ARRAY['Active'::character varying, 'Cancelled'::character varying, 'Stopped'::character varying, 'Fulfilled'::character varying])::text[])) AND ((reason)::text = ANY ((ARRAY['RequestChanged'::character varying, 'RequestClosed'::character varying, 'AccessRevoked'::character varying, 'ChecksFailed'::character varying, 'ChecksConfigurationError'::character varying, 'MergeConflict'::character varying, 'RequestBranchMissing'::character varying, 'ParentRewritten'::character varying, 'ParentClosed'::character varying, 'AncestorBlocked'::character varying, 'NeedsMainUpdate'::character varying])::text[])) AND (((status)::text = 'Stopped'::text) = (reason IS NOT NULL)) AND (created_position > 0) AND ((claim_token IS NULL) = (claim_expires_at_unix IS NULL)) AND (((status)::text = 'Active'::text) OR (claim_token IS NULL)) AND (attempt >= 0) AND (next_attempt_at_unix >= 0) AND ((last_error IS NULL) OR ((octet_length(last_error) >= 1) AND (octet_length(last_error) <= 8192))) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix)))
);

CREATE TABLE scope_request_check_evaluations (
    request_id character varying NOT NULL,
    head_oid character varying NOT NULL,
    state character varying NOT NULL,
    message text,
    checks jsonb NOT NULL,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    tested_oid character varying NOT NULL,
    check_private_main_oid character varying,
    check_public_base_oid character varying,
    changes_github_workflows boolean,
    id text NOT NULL,
    revision_id text NOT NULL,
    base_version bigint NOT NULL,
    review_base_oid text NOT NULL,
    github_repository_id bigint,
    CONSTRAINT scope_request_check_evaluation_check_commit CHECK ((((check_private_main_oid IS NULL) = (check_public_base_oid IS NULL)) AND ((check_private_main_oid IS NULL) OR ((tested_oid)::text <> (head_oid)::text)) AND ((check_private_main_oid IS NULL) OR ((length((check_private_main_oid)::text) = 40) AND (length((check_public_base_oid)::text) = 40))))),
    CONSTRAINT scope_request_check_evaluation_values CHECK (((length((head_oid)::text) = 40) AND (length((tested_oid)::text) = 40) AND ((state)::text = ANY ((ARRAY['no-checks'::character varying, 'awaiting-approval'::character varying, 'started'::character varying, 'configuration-error'::character varying])::text[])) AND (jsonb_typeof(checks) = 'array'::text) AND (NOT (checks @? '$[*]?(!(exists (@."name")) || @."name".type() != "string")'::jsonpath)) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix) AND (((state)::text = 'configuration-error'::text) = (length(btrim(COALESCE(message, ''::text))) > 0)) AND (((state)::text <> 'no-checks'::text) OR (jsonb_array_length(checks) = 0)) AND (((state)::text <> ALL ((ARRAY['awaiting-approval'::character varying, 'started'::character varying])::text[])) OR (jsonb_array_length(checks) > 0)))),
    CONSTRAINT scope_request_check_identity_values CHECK (((length(id) > 0) AND (length(revision_id) > 0) AND (base_version > 0) AND (length(review_base_oid) = 40) AND ((github_repository_id IS NULL) OR (github_repository_id > 0))))
);

CREATE TABLE scope_request_claims (
    request_id character varying NOT NULL,
    claimer_user_id character varying NOT NULL,
    claimed_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_claim_values CHECK (((claimed_at_unix >= 0) AND (updated_at_unix >= claimed_at_unix)))
);

CREATE TABLE scope_request_discussion_read_states (
    discussion_id character varying NOT NULL,
    user_id character varying NOT NULL,
    read_through_position bigint CONSTRAINT scope_request_discussion_read_st_read_through_position_not_null NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_discussion_read_values CHECK (((read_through_position >= 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_request_discussion_replies (
    id character varying NOT NULL,
    discussion_id character varying NOT NULL,
    "position" bigint NOT NULL,
    author_user_id character varying,
    body_markdown text NOT NULL,
    reply_to_reply_id character varying,
    client_reply_id character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    author_github_user_id bigint,
    source_url text,
    CONSTRAINT scope_request_discussion_reply_author CHECK ((((author_github_user_id IS NULL) AND (source_url IS NULL)) OR ((author_github_user_id IS NOT NULL) AND (author_user_id IS NULL) AND (source_url IS NOT NULL) AND (length(btrim(source_url)) > 0)))),
    CONSTRAINT scope_request_discussion_reply_values CHECK ((("position" > 0) AND (length(btrim(body_markdown)) > 0) AND (created_at_unix >= 0)))
);

CREATE TABLE scope_request_discussions (
    id character varying NOT NULL,
    request_id character varying NOT NULL,
    opened_position bigint NOT NULL,
    last_activity_position bigint NOT NULL,
    author_user_id character varying,
    body_markdown text NOT NULL,
    status character varying NOT NULL,
    client_discussion_id character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    resolved_at_unix bigint,
    resolved_by_user_id character varying,
    revision_id character varying,
    commit_oid character varying,
    path text,
    line_side character varying,
    start_line integer,
    end_line integer,
    author_github_user_id bigint,
    source_url text,
    resolved_by_github_user_id bigint,
    github_resolution_applied boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_request_discussion_author CHECK ((((author_github_user_id IS NULL) AND (source_url IS NULL)) OR ((author_github_user_id IS NOT NULL) AND (author_user_id IS NULL) AND (source_url IS NOT NULL) AND (length(btrim(source_url)) > 0)))),
    CONSTRAINT scope_request_discussion_line_anchor CHECK ((((line_side IS NULL) AND (start_line IS NULL) AND (end_line IS NULL)) OR ((line_side IS NOT NULL) AND (start_line IS NOT NULL) AND (end_line IS NOT NULL) AND ((line_side)::text = ANY ((ARRAY['Old'::character varying, 'New'::character varying])::text[])) AND (path IS NOT NULL) AND (start_line >= 1) AND (end_line >= start_line)))),
    CONSTRAINT scope_request_discussion_resolver CHECK (((resolved_by_user_id IS NULL) OR (resolved_by_github_user_id IS NULL))),
    CONSTRAINT scope_request_discussion_values CHECK (((opened_position > 0) AND (last_activity_position >= opened_position) AND ((status)::text = ANY ((ARRAY['Open'::character varying, 'Resolved'::character varying])::text[])) AND (length(btrim(body_markdown)) > 0) AND (created_at_unix >= 0) AND ((resolved_at_unix IS NULL) OR (resolved_at_unix >= 0)) AND ((commit_oid IS NULL) OR (revision_id IS NOT NULL)) AND ((path IS NULL) OR (revision_id IS NOT NULL))))
);

CREATE TABLE scope_request_events (
    id character varying NOT NULL,
    request_id character varying NOT NULL,
    actor_user_id character varying,
    kind character varying NOT NULL,
    "position" bigint NOT NULL,
    payload jsonb NOT NULL,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_event_values CHECK ((("position" > 0) AND (created_at_unix >= 0)))
);

CREATE TABLE scope_request_invitees (
    request_id character varying NOT NULL,
    user_id character varying NOT NULL,
    invited_by_user_id character varying,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_invitee_values CHECK ((created_at_unix >= 0))
);

CREATE TABLE scope_request_links (
    resolving_request_id character varying NOT NULL,
    resolved_request_id character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_link_values CHECK ((((resolving_request_id)::text <> (resolved_request_id)::text) AND (created_at_unix >= 0)))
);

CREATE TABLE scope_request_media_abandoned_objects (
    object_key text NOT NULL,
    attachment_id text NOT NULL,
    created_at_unix bigint NOT NULL,
    deleted_at_unix bigint,
    reconciled_at_unix bigint
);

CREATE TABLE scope_request_media_attachments (
    id text NOT NULL,
    repository_id text NOT NULL,
    request_id text NOT NULL,
    uploader_user_id text NOT NULL,
    upload_id text NOT NULL,
    operation_id text NOT NULL,
    target_json jsonb NOT NULL,
    filename text NOT NULL,
    declared_media_type text NOT NULL,
    detected_media_type text,
    kind text NOT NULL,
    size_bytes bigint NOT NULL,
    sha256 text NOT NULL,
    state text NOT NULL,
    original_manifest_id text,
    original_validated_at_unix bigint,
    failure_json jsonb,
    image_width integer,
    image_height integer,
    video_width integer,
    video_height integer,
    video_duration_millis bigint,
    reserved_source_bytes bigint NOT NULL,
    reserved_derivative_bytes bigint CONSTRAINT scope_request_media_attachme_reserved_derivative_bytes_not_null NOT NULL,
    actual_derivative_bytes bigint,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    upload_expires_at_unix bigint NOT NULL,
    unbound_expires_at_unix bigint,
    budget_released_at_unix bigint,
    CONSTRAINT scope_request_media_attachments_actual_derivative_bytes_check CHECK (((actual_derivative_bytes IS NULL) OR (actual_derivative_bytes >= 0))),
    CONSTRAINT scope_request_media_attachments_image_height_check CHECK (((image_height IS NULL) OR (image_height > 0))),
    CONSTRAINT scope_request_media_attachments_image_width_check CHECK (((image_width IS NULL) OR (image_width > 0))),
    CONSTRAINT scope_request_media_attachments_kind_check CHECK ((kind = ANY (ARRAY['Photo'::text, 'Video'::text]))),
    CONSTRAINT scope_request_media_attachments_reserved_derivative_bytes_check CHECK ((reserved_derivative_bytes >= 0)),
    CONSTRAINT scope_request_media_attachments_reserved_source_bytes_check CHECK ((reserved_source_bytes >= 0)),
    CONSTRAINT scope_request_media_attachments_size_bytes_check CHECK ((size_bytes >= 0)),
    CONSTRAINT scope_request_media_attachments_state_check CHECK ((state = ANY (ARRAY['Prepared'::text, 'Uploaded'::text, 'Processing'::text, 'Ready'::text, 'Failed'::text, 'Rejected'::text]))),
    CONSTRAINT scope_request_media_attachments_video_duration_millis_check CHECK (((video_duration_millis IS NULL) OR (video_duration_millis >= 0))),
    CONSTRAINT scope_request_media_attachments_video_height_check CHECK (((video_height IS NULL) OR (video_height > 0))),
    CONSTRAINT scope_request_media_attachments_video_width_check CHECK (((video_width IS NULL) OR (video_width > 0))),
    CONSTRAINT scope_request_media_budget_release_time CHECK (((budget_released_at_unix IS NULL) OR (budget_released_at_unix >= 0)))
);

CREATE TABLE scope_request_media_bindings (
    attachment_id text NOT NULL,
    request_id text NOT NULL,
    target_key text NOT NULL,
    target_kind text NOT NULL,
    discussion_id text,
    reply_id text,
    bound_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_media_bindings_check CHECK ((((target_kind = 'Description'::text) AND (discussion_id IS NULL) AND (reply_id IS NULL)) OR ((target_kind = 'Discussion'::text) AND (discussion_id IS NOT NULL) AND (reply_id IS NULL)) OR ((target_kind = 'Reply'::text) AND (discussion_id IS NOT NULL) AND (reply_id IS NOT NULL)))),
    CONSTRAINT scope_request_media_bindings_target_kind_check CHECK ((target_kind = ANY (ARRAY['Description'::text, 'Discussion'::text, 'Reply'::text])))
);

CREATE TABLE scope_request_media_cleanup_jobs (
    attachment_id text NOT NULL,
    repository_id text NOT NULL,
    reason text NOT NULL,
    state text NOT NULL,
    available_at_unix bigint NOT NULL,
    lease_token text,
    lease_generation bigint DEFAULT 0 NOT NULL,
    lease_expires_at_unix bigint,
    attempt integer DEFAULT 0 NOT NULL,
    last_error text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    completed_at_unix bigint,
    traceparent text,
    reconciled_at_unix bigint,
    CONSTRAINT scope_request_media_cleanup_jobs_attempt_check CHECK ((attempt >= 0)),
    CONSTRAINT scope_request_media_cleanup_jobs_check CHECK ((((state = 'Leased'::text) AND (lease_token IS NOT NULL) AND (lease_expires_at_unix IS NOT NULL)) OR (state <> 'Leased'::text))),
    CONSTRAINT scope_request_media_cleanup_jobs_lease_generation_check CHECK ((lease_generation >= 0)),
    CONSTRAINT scope_request_media_cleanup_jobs_reason_check CHECK ((reason = ANY (ARRAY['IncompleteUploadExpired'::text, 'UnboundDraftExpired'::text, 'RequestDeleted'::text, 'RepositoryDeleted'::text]))),
    CONSTRAINT scope_request_media_cleanup_jobs_state_check CHECK ((state = ANY (ARRAY['Queued'::text, 'Leased'::text, 'Completed'::text])))
);

CREATE TABLE scope_request_media_derivatives (
    id text NOT NULL,
    attachment_id text NOT NULL,
    manifest_id text NOT NULL,
    kind text NOT NULL,
    media_type text NOT NULL,
    size_bytes bigint NOT NULL,
    sha256 text NOT NULL,
    width integer,
    height integer,
    duration_millis bigint,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_media_derivatives_duration_millis_check CHECK (((duration_millis IS NULL) OR (duration_millis >= 0))),
    CONSTRAINT scope_request_media_derivatives_height_check CHECK (((height IS NULL) OR (height > 0))),
    CONSTRAINT scope_request_media_derivatives_kind_check CHECK ((kind = ANY (ARRAY['ImagePreview'::text, 'VideoPlayback'::text, 'VideoPoster'::text]))),
    CONSTRAINT scope_request_media_derivatives_size_bytes_check CHECK ((size_bytes >= 0)),
    CONSTRAINT scope_request_media_derivatives_width_check CHECK (((width IS NULL) OR (width > 0)))
);

CREATE TABLE scope_request_media_manifest_chunks (
    manifest_id text NOT NULL,
    chunk_index integer NOT NULL,
    object_key text NOT NULL,
    plaintext_offset bigint NOT NULL,
    plaintext_size_bytes bigint CONSTRAINT scope_request_media_manifest_chun_plaintext_size_bytes_not_null NOT NULL,
    sha256 text NOT NULL,
    CONSTRAINT scope_request_media_manifest_chunks_chunk_index_check CHECK ((chunk_index > 0)),
    CONSTRAINT scope_request_media_manifest_chunks_plaintext_offset_check CHECK ((plaintext_offset >= 0)),
    CONSTRAINT scope_request_media_manifest_chunks_plaintext_size_bytes_check CHECK ((plaintext_size_bytes > 0))
);

CREATE TABLE scope_request_media_manifests (
    id text NOT NULL,
    attachment_id text NOT NULL,
    derivative_id text,
    media_type text NOT NULL,
    size_bytes bigint NOT NULL,
    sha256 text NOT NULL,
    completed_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_media_manifests_size_bytes_check CHECK ((size_bytes >= 0))
);

CREATE TABLE scope_request_media_orphan_cleanup_leases (
    attachment_id text CONSTRAINT scope_request_media_orphan_cleanup_lease_attachment_id_not_null NOT NULL,
    lease_token text NOT NULL,
    lease_generation bigint CONSTRAINT scope_request_media_orphan_cleanup_le_lease_generation_not_null NOT NULL,
    lease_expires_at_unix bigint CONSTRAINT scope_request_media_orphan_clean_lease_expires_at_unix_not_null NOT NULL,
    attempt integer NOT NULL,
    updated_at_unix bigint CONSTRAINT scope_request_media_orphan_cleanup_lea_updated_at_unix_not_null NOT NULL,
    CONSTRAINT scope_request_media_orphan_cleanup_lease_lease_generation_check CHECK ((lease_generation > 0)),
    CONSTRAINT scope_request_media_orphan_cleanup_leases_attempt_check CHECK ((attempt > 0))
);

CREATE TABLE scope_request_media_processing_jobs (
    attachment_id text NOT NULL,
    state text NOT NULL,
    available_at_unix bigint NOT NULL,
    lease_token text,
    lease_generation bigint DEFAULT 0 NOT NULL,
    lease_expires_at_unix bigint,
    attempt integer DEFAULT 0 NOT NULL,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    traceparent text,
    CONSTRAINT scope_request_media_processing_jobs_attempt_check CHECK ((attempt >= 0)),
    CONSTRAINT scope_request_media_processing_jobs_check CHECK ((((state = 'Leased'::text) AND (lease_token IS NOT NULL) AND (lease_expires_at_unix IS NOT NULL)) OR (state <> 'Leased'::text))),
    CONSTRAINT scope_request_media_processing_jobs_lease_generation_check CHECK ((lease_generation >= 0)),
    CONSTRAINT scope_request_media_processing_jobs_state_check CHECK ((state = ANY (ARRAY['Queued'::text, 'Leased'::text, 'Completed'::text, 'Canceled'::text])))
);

CREATE TABLE scope_request_media_processing_objects (
    object_key text NOT NULL,
    attachment_id text NOT NULL,
    lease_generation bigint CONSTRAINT scope_request_media_processing_object_lease_generation_not_null NOT NULL,
    state text NOT NULL,
    manifest_id text,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    reconciled_at_unix bigint,
    CONSTRAINT scope_request_media_processing_objects_check CHECK ((((state = 'Adopted'::text) AND (manifest_id IS NOT NULL)) OR (state <> 'Adopted'::text))),
    CONSTRAINT scope_request_media_processing_objects_lease_generation_check CHECK ((lease_generation > 0)),
    CONSTRAINT scope_request_media_processing_objects_state_check CHECK ((state = ANY (ARRAY['Pending'::text, 'Adopted'::text, 'Orphaned'::text, 'Deleted'::text])))
);

CREATE TABLE scope_request_media_retry_operations (
    attachment_id text NOT NULL,
    operation_id text NOT NULL,
    created_at_unix bigint NOT NULL
);

CREATE TABLE scope_request_media_upload_parts (
    attachment_id text NOT NULL,
    upload_id text NOT NULL,
    part_number integer NOT NULL,
    plaintext_size_bytes bigint NOT NULL,
    sha256 text NOT NULL,
    object_key text NOT NULL,
    state text NOT NULL,
    write_token text,
    write_expires_at_unix bigint,
    created_at_unix bigint NOT NULL,
    stored_at_unix bigint,
    CONSTRAINT scope_request_media_upload_parts_check CHECK ((((state = 'Stored'::text) AND (stored_at_unix IS NOT NULL) AND (write_token IS NULL) AND (write_expires_at_unix IS NULL)) OR ((state = 'Pending'::text) AND (write_token IS NOT NULL) AND (write_expires_at_unix IS NOT NULL)))),
    CONSTRAINT scope_request_media_upload_parts_part_number_check CHECK ((part_number > 0)),
    CONSTRAINT scope_request_media_upload_parts_plaintext_size_bytes_check CHECK ((plaintext_size_bytes > 0)),
    CONSTRAINT scope_request_media_upload_parts_state_check CHECK ((state = ANY (ARRAY['Pending'::text, 'Stored'::text])))
);

CREATE TABLE scope_request_ratings (
    id character varying NOT NULL,
    request_id character varying NOT NULL,
    rater_user_id character varying NOT NULL,
    subject_user_id character varying NOT NULL,
    score integer NOT NULL,
    reason text NOT NULL,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_request_rating_participants_distinct CHECK (((rater_user_id)::text <> (subject_user_id)::text)),
    CONSTRAINT scope_request_rating_reason CHECK (((reason = btrim(reason)) AND ((octet_length(reason) >= 1) AND (octet_length(reason) <= 1024)))),
    CONSTRAINT scope_request_rating_score CHECK (((score >= 1) AND (score <= 5))),
    CONSTRAINT scope_request_rating_time CHECK ((created_at_unix >= 0))
);

CREATE TABLE scope_request_revision_diff_files (
    revision_id character varying NOT NULL,
    path text NOT NULL,
    additions bigint,
    deletions bigint,
    renamed_from text,
    old_file_deletions bigint,
    new_file_additions bigint,
    CONSTRAINT scope_request_revision_diff_file_renames CHECK ((((renamed_from IS NULL) OR (length(renamed_from) > 1)) AND ((renamed_from IS NOT NULL) OR ((old_file_deletions IS NULL) AND (new_file_additions IS NULL))) AND ((old_file_deletions IS NULL) OR (old_file_deletions >= 0)) AND ((new_file_additions IS NULL) OR (new_file_additions >= 0)))),
    CONSTRAINT scope_request_revision_diff_file_values CHECK (((length(path) > 1) AND ((additions IS NULL) = (deletions IS NULL)) AND ((additions IS NULL) OR ((additions >= 0) AND (deletions >= 0)))))
);

CREATE TABLE scope_request_revision_diff_stats (
    revision_id character varying NOT NULL,
    additions bigint NOT NULL,
    deletions bigint NOT NULL,
    changed_files bigint NOT NULL,
    files_listed boolean NOT NULL,
    CONSTRAINT scope_request_revision_diff_stat_values CHECK (((additions >= 0) AND (deletions >= 0) AND (changed_files >= 0)))
);

CREATE TABLE scope_request_revisions (
    id character varying NOT NULL,
    request_id character varying NOT NULL,
    "position" bigint NOT NULL,
    actor_user_id character varying,
    old_head_oid character varying NOT NULL,
    new_head_oid character varying NOT NULL,
    created_at_unix bigint NOT NULL,
    main_ancestor_oid character varying CONSTRAINT scope_request_revisions_base_main_oid_not_null NOT NULL,
    rewrote_history boolean NOT NULL,
    base_kind text NOT NULL,
    review_base_oid text NOT NULL,
    base_version bigint NOT NULL,
    parent_request_id text,
    parent_revision_id text,
    parent_head_oid text,
    CONSTRAINT scope_request_revision_base CHECK ((length((main_ancestor_oid)::text) > 0)),
    CONSTRAINT scope_request_revision_values CHECK ((("position" > 0) AND (created_at_unix >= 0) AND (length((old_head_oid)::text) > 0) AND (length((new_head_oid)::text) > 0))),
    CONSTRAINT scope_request_revisions_base_values CHECK ((((base_kind = 'Main'::text) AND (parent_request_id IS NULL) AND (parent_revision_id IS NULL) AND (parent_head_oid IS NULL)) OR ((base_kind = 'Request'::text) AND (parent_request_id IS NOT NULL) AND (parent_revision_id IS NOT NULL) AND (parent_head_oid IS NOT NULL) AND (parent_request_id <> (request_id)::text) AND (length(parent_request_id) > 0) AND (length(parent_revision_id) > 0) AND (length(parent_head_oid) = 40) AND (review_base_oid = parent_head_oid)))),
    CONSTRAINT scope_request_revisions_base_version_check CHECK ((base_version > 0))
);

CREATE TABLE scope_requests (
    id character varying NOT NULL,
    repo_id character varying NOT NULL,
    name character varying,
    author_user_id character varying,
    author_role character varying NOT NULL,
    audience character varying NOT NULL,
    main_ancestor_oid character varying,
    head_oid character varying,
    title text NOT NULL,
    description_markdown text NOT NULL,
    activity_version bigint NOT NULL,
    submitted_at_unix bigint,
    closed_at_unix bigint,
    closed_by_user_id character varying,
    merged_at_unix bigint,
    merged_by_user_id character varying,
    merged_head_oid character varying,
    merged_main_oid character varying,
    created_at_unix bigint NOT NULL,
    updated_at_unix bigint NOT NULL,
    base_kind text,
    review_base_oid text,
    base_version bigint,
    current_check_evaluation_id text,
    parent_request_id text,
    parent_revision_id text,
    parent_head_oid text,
    stack_status text,
    stack_depth integer,
    pushed_at_unix bigint,
    asker_github_user_id bigint,
    github_issue_number bigint,
    ask_source_url text,
    ask_text_markdown text,
    asked_at_unix bigint,
    close_reason character varying,
    close_named_request_id character varying,
    ask_number bigint,
    asker_user_id character varying,
    is_open_audience boolean DEFAULT false NOT NULL,
    merged_onto_main_oid character varying,
    CONSTRAINT scope_request_ask CHECK ((((ask_number IS NULL) AND (asker_user_id IS NULL) AND (asker_github_user_id IS NULL) AND (github_issue_number IS NULL) AND (ask_source_url IS NULL) AND (ask_text_markdown IS NULL) AND (asked_at_unix IS NULL)) OR ((ask_number IS NOT NULL) AND (ask_number > 0) AND (ask_text_markdown IS NOT NULL) AND (asked_at_unix IS NOT NULL) AND (asked_at_unix >= 0) AND (asked_at_unix <= created_at_unix) AND (((asker_github_user_id IS NULL) AND (github_issue_number IS NULL) AND (ask_source_url IS NULL)) OR ((asker_user_id IS NULL) AND (asker_github_user_id IS NOT NULL) AND (github_issue_number IS NOT NULL) AND (github_issue_number > 0) AND (ask_source_url IS NOT NULL) AND (length(btrim(ask_source_url)) > 0)))))),
    CONSTRAINT scope_request_change CHECK ((((name IS NULL) AND (head_oid IS NULL) AND (main_ancestor_oid IS NULL) AND (review_base_oid IS NULL) AND (base_kind IS NULL) AND (base_version IS NULL) AND (stack_status IS NULL) AND (stack_depth IS NULL) AND (parent_request_id IS NULL) AND (parent_revision_id IS NULL) AND (parent_head_oid IS NULL) AND (pushed_at_unix IS NULL) AND (current_check_evaluation_id IS NULL) AND (submitted_at_unix IS NULL) AND (ask_number IS NOT NULL)) OR ((name IS NOT NULL) AND (head_oid IS NOT NULL) AND (length((head_oid)::text) > 0) AND (main_ancestor_oid IS NOT NULL) AND (length((main_ancestor_oid)::text) > 0) AND (review_base_oid IS NOT NULL) AND (length(review_base_oid) > 0) AND (base_kind IS NOT NULL) AND (base_version IS NOT NULL) AND (base_version > 0) AND (stack_status IS NOT NULL) AND (stack_depth IS NOT NULL)))),
    CONSTRAINT scope_request_close_named_request CHECK (((close_named_request_id IS NULL) OR (((close_reason)::text = ANY ((ARRAY['completed'::character varying, 'duplicate'::character varying])::text[])) AND ((close_named_request_id)::text <> (id)::text)))),
    CONSTRAINT scope_request_close_reason CHECK ((((close_reason IS NULL) OR ((close_reason IS NOT NULL) AND ((close_reason)::text = ANY ((ARRAY['completed'::character varying, 'not_planned'::character varying, 'duplicate'::character varying])::text[])) AND (closed_at_unix IS NOT NULL))) AND ((closed_at_unix IS NULL) OR (submitted_at_unix IS NOT NULL) OR ((ask_number IS NOT NULL) AND (close_reason IS NOT NULL))))),
    CONSTRAINT scope_request_identity_values CHECK ((((name)::text ~ '^[a-z0-9][a-z0-9-]{0,47}$'::text) AND ((name)::text <> ALL (ARRAY[('main'::character varying)::text, ('head'::character varying)::text, ('scope'::character varying)::text])) AND (length(btrim((audience)::text)) > 0) AND ((author_role)::text = ANY (ARRAY[('Public'::character varying)::text, ('Member'::character varying)::text, ('Owner'::character varying)::text])))),
    CONSTRAINT scope_request_merge_coherence CHECK ((((merged_at_unix IS NULL) AND (merged_by_user_id IS NULL) AND (merged_head_oid IS NULL) AND (merged_main_oid IS NULL)) OR ((submitted_at_unix IS NOT NULL) AND (merged_at_unix IS NOT NULL) AND (merged_head_oid IS NOT NULL) AND (length((merged_head_oid)::text) > 0) AND (merged_main_oid IS NOT NULL) AND (length((merged_main_oid)::text) > 0)))),
    CONSTRAINT scope_request_merged_onto_main CHECK (((merged_onto_main_oid IS NULL) OR ((merged_main_oid IS NOT NULL) AND (length((merged_onto_main_oid)::text) > 0) AND ((merged_onto_main_oid)::text <> (merged_main_oid)::text)))),
    CONSTRAINT scope_request_nonnegative_values CHECK (((activity_version >= 0) AND (created_at_unix >= 0) AND (updated_at_unix >= created_at_unix) AND ((submitted_at_unix IS NULL) OR ((submitted_at_unix >= created_at_unix) AND (submitted_at_unix <= updated_at_unix))) AND ((closed_at_unix IS NULL) OR ((closed_at_unix >= created_at_unix) AND (closed_at_unix <= updated_at_unix))) AND ((merged_at_unix IS NULL) OR ((merged_at_unix >= created_at_unix) AND (merged_at_unix <= updated_at_unix))))),
    CONSTRAINT scope_request_submission_coherence CHECK ((((closed_at_unix IS NULL) OR (merged_at_unix IS NULL)) AND ((closed_at_unix IS NOT NULL) OR (closed_by_user_id IS NULL)) AND (((submitted_at_unix IS NULL) AND (merged_at_unix IS NULL)) OR ((submitted_at_unix IS NOT NULL) AND ((closed_at_unix IS NULL) OR (closed_at_unix >= submitted_at_unix)) AND ((merged_at_unix IS NULL) OR (merged_at_unix >= submitted_at_unix)))))),
    CONSTRAINT scope_requests_base_values CHECK ((((base_kind = 'Main'::text) AND (parent_request_id IS NULL) AND (parent_revision_id IS NULL) AND (parent_head_oid IS NULL) AND (stack_depth = 1) AND (stack_status = ANY (ARRAY['main'::text, 'integration_conflict'::text, 'needs_main_update'::text]))) OR ((base_kind = 'Request'::text) AND (parent_request_id IS NOT NULL) AND (parent_revision_id IS NOT NULL) AND (parent_head_oid IS NOT NULL) AND (parent_request_id <> (id)::text) AND (length(parent_request_id) > 0) AND (length(parent_revision_id) > 0) AND (length(parent_head_oid) = 40) AND (review_base_oid = parent_head_oid) AND ((stack_depth >= 2) AND (stack_depth <= 33)) AND (stack_status = ANY (ARRAY['waiting_for_parent'::text, 'parent_extended'::text, 'parent_rewritten'::text, 'parent_closed'::text, 'ancestor_blocked'::text, 'integration_conflict'::text, 'needs_main_update'::text]))))),
    CONSTRAINT scope_requests_base_version_check CHECK ((base_version > 0))
);

CREATE TABLE scope_users (
    id character varying NOT NULL,
    handle character varying NOT NULL,
    email character varying NOT NULL,
    email_verified boolean NOT NULL
);

CREATE TABLE scope_vcs_delta_log (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    zone_seq bigint NOT NULL,
    repo_seq bigint DEFAULT 0 NOT NULL,
    change_id text NOT NULL,
    parent_seq bigint NOT NULL,
    author_id text NOT NULL,
    message text NOT NULL,
    occurred_at_unix bigint NOT NULL,
    ops_json jsonb NOT NULL,
    has_other_zones boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_vcs_delta_log_values CHECK (((zone_seq > 0) AND (parent_seq = (zone_seq - 1)) AND (length(btrim(change_id)) > 0) AND (jsonb_typeof(ops_json) = 'array'::text)))
);

CREATE TABLE scope_vcs_git_anchors (
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    view_id text NOT NULL,
    zone_seqs text NOT NULL,
    repo_seq bigint NOT NULL,
    git_oid text NOT NULL,
    commit_object text NOT NULL,
    CONSTRAINT scope_vcs_git_anchors_git_oid_check CHECK ((char_length(git_oid) = 40)),
    CONSTRAINT scope_vcs_git_anchors_repo_seq_check CHECK ((repo_seq >= 0))
);

CREATE TABLE scope_vcs_github_commits (
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    github_repository_id bigint NOT NULL,
    zone_seqs text NOT NULL,
    repo_seq bigint NOT NULL,
    git_oid text NOT NULL,
    commit_object text NOT NULL,
    CONSTRAINT scope_vcs_github_commits_git_oid_check CHECK ((char_length(git_oid) = 40)),
    CONSTRAINT scope_vcs_github_commits_repo_seq_check CHECK ((repo_seq >= 0))
);

CREATE TABLE scope_vcs_main_states (
    repo_id text NOT NULL,
    main_oid text NOT NULL,
    repo_seq bigint NOT NULL,
    CONSTRAINT scope_vcs_main_states_main_oid_check CHECK ((char_length(main_oid) = 40)),
    CONSTRAINT scope_vcs_main_states_repo_seq_check CHECK ((repo_seq > 0))
);

CREATE TABLE scope_vcs_manifest_chunks (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    chunk_key text NOT NULL COLLATE pg_catalog."C",
    chunk_id text NOT NULL,
    entry_count bigint NOT NULL,
    chunk_bytes bytea NOT NULL,
    updated_at_unix bigint NOT NULL,
    CONSTRAINT scope_vcs_manifest_chunks_values CHECK (((length(chunk_id) = 64) AND (entry_count >= 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_vcs_objects (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    object_id text NOT NULL,
    storage_kind text NOT NULL,
    slab_id text,
    inline_bytes bytea,
    size_bytes bigint NOT NULL,
    CONSTRAINT scope_vcs_objects_location CHECK ((((storage_kind = 'inline'::text) AND (inline_bytes IS NOT NULL) AND (slab_id IS NULL)) OR ((storage_kind = 'slab'::text) AND (slab_id IS NOT NULL) AND (inline_bytes IS NULL)))),
    CONSTRAINT scope_vcs_objects_size CHECK ((size_bytes >= 0)),
    CONSTRAINT scope_vcs_objects_storage_kind_check CHECK ((storage_kind = ANY (ARRAY['inline'::text, 'slab'::text])))
);

CREATE TABLE scope_vcs_path_versions (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    path text NOT NULL,
    zone_seq bigint NOT NULL,
    mode smallint,
    object_id text,
    size_bytes bigint,
    deleted boolean NOT NULL,
    is_latest boolean NOT NULL,
    CONSTRAINT scope_vcs_path_versions_values CHECK (((zone_seq > 0) AND ((deleted AND (mode IS NULL) AND (object_id IS NULL) AND (size_bytes IS NULL)) OR ((NOT deleted) AND (mode IS NOT NULL) AND (mode = ANY (ARRAY[0, 1, 2])) AND (object_id IS NOT NULL) AND (size_bytes IS NOT NULL) AND (size_bytes >= 0)))))
);

CREATE TABLE scope_vcs_pending_slabs (
    object_key text NOT NULL,
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    zone_id text NOT NULL,
    slab_id text NOT NULL,
    created_at_unix bigint NOT NULL,
    reclaiming boolean DEFAULT false NOT NULL,
    CONSTRAINT scope_vcs_pending_slabs_values CHECK (((length(btrim(object_key)) > 0) AND (length(btrim(repo_id)) > 0) AND (length(btrim(incarnation_id)) > 0) AND (length(btrim(zone_id)) > 0) AND (length(btrim(slab_id)) > 0) AND (created_at_unix >= 0)))
);

CREATE TABLE scope_vcs_request_objects (
    revision_id text NOT NULL,
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    object_id text NOT NULL,
    CONSTRAINT scope_vcs_request_objects_object_id_check CHECK ((char_length(object_id) = 64))
);

CREATE TABLE scope_vcs_request_revisions (
    revision_id text NOT NULL,
    repo_id text NOT NULL,
    request_id text NOT NULL,
    head_oid text NOT NULL,
    base_zone_seqs_json jsonb NOT NULL,
    ops_json jsonb NOT NULL,
    base_ops_json jsonb DEFAULT '{}'::jsonb NOT NULL,
    message text DEFAULT ''::text NOT NULL,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_vcs_request_revisions_created_at_unix_check CHECK ((created_at_unix >= 0)),
    CONSTRAINT scope_vcs_request_revisions_head_oid_check CHECK ((char_length(head_oid) = 40))
);

CREATE TABLE scope_vcs_slabs (
    repo_id text NOT NULL,
    incarnation_id text NOT NULL,
    zone_id text NOT NULL,
    slab_id text NOT NULL,
    object_key text NOT NULL,
    key_version smallint DEFAULT 1 NOT NULL,
    min_seq bigint NOT NULL,
    max_seq bigint NOT NULL,
    compressed_bytes bigint NOT NULL,
    created_at_unix bigint NOT NULL,
    CONSTRAINT scope_vcs_slabs_values CHECK (((length(btrim(incarnation_id)) > 0) AND (key_version > 0) AND (min_seq >= 0) AND (max_seq >= min_seq) AND (compressed_bytes >= 0)))
);

CREATE TABLE scope_vcs_upload_tickets (
    ticket_id text NOT NULL,
    repo_id text NOT NULL,
    view_id text NOT NULL,
    author_id text NOT NULL,
    incarnation_id text NOT NULL,
    policy_digest text NOT NULL,
    expected_zone_seqs_json jsonb NOT NULL,
    expires_at_unix bigint NOT NULL
);

CREATE TABLE scope_vcs_zone_frontiers (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    head_seq bigint DEFAULT 0 NOT NULL,
    last_change_id text,
    last_repo_seq bigint DEFAULT 0 NOT NULL,
    policy_digest text DEFAULT ''::text NOT NULL,
    updated_at_unix bigint NOT NULL,
    history_floor_seq bigint DEFAULT 0 NOT NULL,
    CONSTRAINT scope_vcs_zone_frontiers_history_floor CHECK (((history_floor_seq >= 0) AND (history_floor_seq <= head_seq))),
    CONSTRAINT scope_vcs_zone_frontiers_values CHECK (((length(btrim(zone_id)) > 0) AND (head_seq >= 0) AND (last_repo_seq >= 0) AND (updated_at_unix >= 0)))
);

CREATE TABLE scope_vcs_zone_manifests (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    manifest_id text NOT NULL,
    manifest_bytes bytea,
    updated_at_unix bigint NOT NULL,
    layout text DEFAULT 'whole'::text NOT NULL,
    entry_count bigint DEFAULT 0 NOT NULL,
    CONSTRAINT scope_vcs_zone_manifests_layout CHECK (((entry_count >= 0) AND (((layout = 'whole'::text) AND (manifest_bytes IS NOT NULL)) OR ((layout = 'chunked'::text) AND (manifest_bytes IS NULL))))),
    CONSTRAINT scope_vcs_zone_manifests_values CHECK (((length(manifest_id) = 64) AND (updated_at_unix >= 0)))
);

ALTER TABLE ONLY scope_auth_identities
    ADD CONSTRAINT pk_scope_auth_identities PRIMARY KEY (provider, subject);

ALTER TABLE ONLY scope_repository_members
    ADD CONSTRAINT pk_scope_repository_members PRIMARY KEY (repo_id, user_id);

ALTER TABLE ONLY scope_clerk_user_deletions
    ADD CONSTRAINT scope_clerk_user_deletions_pkey PRIMARY KEY (clerk_user_id);

ALTER TABLE ONLY scope_cli_browser_logins
    ADD CONSTRAINT scope_cli_browser_logins_pkey PRIMARY KEY (request_id);

ALTER TABLE ONLY scope_cli_device_logins
    ADD CONSTRAINT scope_cli_device_logins_pkey PRIMARY KEY (device_code_hash);

ALTER TABLE ONLY scope_cli_device_logins
    ADD CONSTRAINT scope_cli_device_logins_user_code_hash_key UNIQUE (user_code_hash);

ALTER TABLE ONLY scope_cli_exchange_grants
    ADD CONSTRAINT scope_cli_exchange_grants_pkey PRIMARY KEY (grant_hash);

ALTER TABLE ONLY scope_cli_session_retired_tokens
    ADD CONSTRAINT scope_cli_session_retired_tokens_pkey PRIMARY KEY (token_hash);

ALTER TABLE ONLY scope_cli_sessions
    ADD CONSTRAINT scope_cli_sessions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_cli_sessions
    ADD CONSTRAINT scope_cli_sessions_token_hash_key UNIQUE (token_hash);

ALTER TABLE ONLY scope_dependency_analysis_jobs
    ADD CONSTRAINT scope_dependency_analysis_jobs_pkey PRIMARY KEY (repo_id);

ALTER TABLE ONLY scope_dependency_blob_extractions
    ADD CONSTRAINT scope_dependency_blob_extractions_pkey PRIMARY KEY (repo_id, incarnation_id, blob_oid, extractor_version);

ALTER TABLE ONLY scope_dependency_graphs
    ADD CONSTRAINT scope_dependency_graphs_pkey PRIMARY KEY (repo_id, view_id, view_manifest_hash, extractor_versions_key);

ALTER TABLE ONLY scope_dependency_view_jobs
    ADD CONSTRAINT scope_dependency_view_jobs_pkey PRIMARY KEY (repo_id, view_id);

ALTER TABLE ONLY scope_github_accounts
    ADD CONSTRAINT scope_github_accounts_pkey PRIMARY KEY (github_user_id);

ALTER TABLE ONLY scope_github_check_refreshes
    ADD CONSTRAINT scope_github_check_refreshes_pkey PRIMARY KEY (repo_id, github_repository_id, commit_oid);

ALTER TABLE ONLY scope_github_check_runs
    ADD CONSTRAINT scope_github_check_runs_pkey PRIMARY KEY (github_check_run_id);

ALTER TABLE ONLY scope_github_connections
    ADD CONSTRAINT scope_github_connections_pkey PRIMARY KEY (repo_id);

ALTER TABLE ONLY scope_github_imported_comments
    ADD CONSTRAINT scope_github_imported_comments_pkey PRIMARY KEY (request_id, client_id);

ALTER TABLE ONLY scope_github_issue_imports
    ADD CONSTRAINT scope_github_issue_imports_pkey PRIMARY KEY (repo_id);

ALTER TABLE ONLY scope_github_pull_requests
    ADD CONSTRAINT scope_github_pull_requests_pkey PRIMARY KEY (request_id);

ALTER TABLE ONLY scope_github_pushes
    ADD CONSTRAINT scope_github_pushes_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_github_required_checks
    ADD CONSTRAINT scope_github_required_checks_pkey PRIMARY KEY (repo_id, name);

ALTER TABLE ONLY scope_github_review_bot_statuses
    ADD CONSTRAINT scope_github_review_bot_statuses_pkey PRIMARY KEY (request_id, login);

ALTER TABLE ONLY scope_github_review_bots
    ADD CONSTRAINT scope_github_review_bots_pkey PRIMARY KEY (repo_id, "position");

ALTER TABLE ONLY scope_github_review_imports
    ADD CONSTRAINT scope_github_review_imports_pkey PRIMARY KEY (request_id, subject, github_subject_id);

ALTER TABLE ONLY scope_github_run_import_counts
    ADD CONSTRAINT scope_github_run_import_counts_pkey PRIMARY KEY (repo_id);

ALTER TABLE ONLY scope_github_run_imports
    ADD CONSTRAINT scope_github_run_imports_pkey PRIMARY KEY (repo_id);

ALTER TABLE ONLY scope_github_skipped_reviews
    ADD CONSTRAINT scope_github_skipped_reviews_pkey PRIMARY KEY (request_id, review_id);

ALTER TABLE ONLY scope_github_webhook_deliveries
    ADD CONSTRAINT scope_github_webhook_deliveries_pkey PRIMARY KEY (delivery_id);

ALTER TABLE ONLY scope_github_workflow_job_log_reads
    ADD CONSTRAINT scope_github_workflow_job_log_reads_pkey PRIMARY KEY (github_job_id);

ALTER TABLE ONLY scope_github_workflow_job_logs
    ADD CONSTRAINT scope_github_workflow_job_logs_pkey PRIMARY KEY (github_job_id);

ALTER TABLE ONLY scope_github_workflow_job_reads
    ADD CONSTRAINT scope_github_workflow_job_reads_pkey PRIMARY KEY (repo_id, github_repository_id, github_run_id);

ALTER TABLE ONLY scope_github_workflow_jobs
    ADD CONSTRAINT scope_github_workflow_jobs_pkey PRIMARY KEY (github_job_id);

ALTER TABLE ONLY scope_github_workflow_run_reads
    ADD CONSTRAINT scope_github_workflow_run_reads_pkey PRIMARY KEY (repo_id, github_repository_id, github_run_id);

ALTER TABLE ONLY scope_github_workflow_runs
    ADD CONSTRAINT scope_github_workflow_runs_pkey PRIMARY KEY (github_run_id);

ALTER TABLE ONLY scope_repositories
    ADD CONSTRAINT scope_repositories_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_repository_invite_emails
    ADD CONSTRAINT scope_repository_invite_emails_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_repository_invite_links
    ADD CONSTRAINT scope_repository_invite_links_pkey PRIMARY KEY (token_hash);

ALTER TABLE ONLY scope_repository_invites
    ADD CONSTRAINT scope_repository_invites_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_attention_states
    ADD CONSTRAINT scope_request_attention_states_pkey PRIMARY KEY (request_id, user_id);

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT scope_request_auto_merge_intents_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_check_evaluations
    ADD CONSTRAINT scope_request_check_evaluations_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_claims
    ADD CONSTRAINT scope_request_claims_pkey PRIMARY KEY (request_id);

ALTER TABLE ONLY scope_request_discussion_read_states
    ADD CONSTRAINT scope_request_discussion_read_states_pkey PRIMARY KEY (discussion_id, user_id);

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT scope_request_discussion_replies_client_key UNIQUE (discussion_id, author_user_id, client_reply_id);

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT scope_request_discussion_replies_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT scope_request_discussion_replies_position_key UNIQUE (discussion_id, "position");

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT scope_request_discussions_client_key UNIQUE (request_id, author_user_id, client_discussion_id);

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT scope_request_discussions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT scope_request_discussions_position_key UNIQUE (request_id, opened_position);

ALTER TABLE ONLY scope_request_events
    ADD CONSTRAINT scope_request_events_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_invitees
    ADD CONSTRAINT scope_request_invitees_pkey PRIMARY KEY (request_id, user_id);

ALTER TABLE ONLY scope_request_links
    ADD CONSTRAINT scope_request_links_pkey PRIMARY KEY (resolving_request_id, resolved_request_id);

ALTER TABLE ONLY scope_request_media_abandoned_objects
    ADD CONSTRAINT scope_request_media_abandoned_objects_pkey PRIMARY KEY (object_key);

ALTER TABLE ONLY scope_request_media_attachments
    ADD CONSTRAINT scope_request_media_attachmen_request_id_uploader_user_id_o_key UNIQUE (request_id, uploader_user_id, operation_id);

ALTER TABLE ONLY scope_request_media_attachments
    ADD CONSTRAINT scope_request_media_attachments_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_media_attachments
    ADD CONSTRAINT scope_request_media_attachments_upload_id_key UNIQUE (upload_id);

ALTER TABLE ONLY scope_request_media_bindings
    ADD CONSTRAINT scope_request_media_bindings_pkey PRIMARY KEY (attachment_id, target_key);

ALTER TABLE ONLY scope_request_media_cleanup_jobs
    ADD CONSTRAINT scope_request_media_cleanup_jobs_pkey PRIMARY KEY (attachment_id);

ALTER TABLE ONLY scope_request_media_derivatives
    ADD CONSTRAINT scope_request_media_derivatives_attachment_id_kind_key UNIQUE (attachment_id, kind);

ALTER TABLE ONLY scope_request_media_derivatives
    ADD CONSTRAINT scope_request_media_derivatives_manifest_id_key UNIQUE (manifest_id);

ALTER TABLE ONLY scope_request_media_derivatives
    ADD CONSTRAINT scope_request_media_derivatives_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_media_manifest_chunks
    ADD CONSTRAINT scope_request_media_manifest_chunks_manifest_id_object_key_key UNIQUE (manifest_id, object_key);

ALTER TABLE ONLY scope_request_media_manifest_chunks
    ADD CONSTRAINT scope_request_media_manifest_chunks_pkey PRIMARY KEY (manifest_id, chunk_index);

ALTER TABLE ONLY scope_request_media_manifests
    ADD CONSTRAINT scope_request_media_manifests_attachment_id_derivative_id_key UNIQUE (attachment_id, derivative_id);

ALTER TABLE ONLY scope_request_media_manifests
    ADD CONSTRAINT scope_request_media_manifests_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_media_orphan_cleanup_leases
    ADD CONSTRAINT scope_request_media_orphan_cleanup_leases_pkey PRIMARY KEY (attachment_id);

ALTER TABLE ONLY scope_request_media_processing_jobs
    ADD CONSTRAINT scope_request_media_processing_jobs_pkey PRIMARY KEY (attachment_id);

ALTER TABLE ONLY scope_request_media_processing_objects
    ADD CONSTRAINT scope_request_media_processing_objects_pkey PRIMARY KEY (object_key);

ALTER TABLE ONLY scope_request_media_retry_operations
    ADD CONSTRAINT scope_request_media_retry_operations_pkey PRIMARY KEY (attachment_id, operation_id);

ALTER TABLE ONLY scope_request_media_upload_parts
    ADD CONSTRAINT scope_request_media_upload_parts_object_key_key UNIQUE (object_key);

ALTER TABLE ONLY scope_request_media_upload_parts
    ADD CONSTRAINT scope_request_media_upload_parts_pkey PRIMARY KEY (attachment_id, part_number);

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT scope_request_rating_one_per_rater UNIQUE (request_id, rater_user_id);

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT scope_request_rating_one_per_subject UNIQUE (request_id, subject_user_id);

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT scope_request_ratings_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_revision_diff_files
    ADD CONSTRAINT scope_request_revision_diff_files_pkey PRIMARY KEY (revision_id, path);

ALTER TABLE ONLY scope_request_revision_diff_stats
    ADD CONSTRAINT scope_request_revision_diff_stats_pkey PRIMARY KEY (revision_id);

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT scope_request_revisions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT scope_request_revisions_position_key UNIQUE (request_id, "position");

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT scope_request_revisions_request_id_key UNIQUE (request_id, id);

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT scope_requests_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT scope_requests_repo_name_key UNIQUE (repo_id, name);

ALTER TABLE ONLY scope_users
    ADD CONSTRAINT scope_users_handle_key UNIQUE (handle);

ALTER TABLE ONLY scope_users
    ADD CONSTRAINT scope_users_pkey PRIMARY KEY (id);

ALTER TABLE ONLY scope_vcs_delta_log
    ADD CONSTRAINT scope_vcs_delta_log_pkey PRIMARY KEY (repo_id, zone_id, zone_seq);

ALTER TABLE ONLY scope_vcs_git_anchors
    ADD CONSTRAINT scope_vcs_git_anchors_pkey PRIMARY KEY (repo_id, incarnation_id, view_id, zone_seqs);

ALTER TABLE ONLY scope_vcs_github_commits
    ADD CONSTRAINT scope_vcs_github_commits_pkey PRIMARY KEY (repo_id, incarnation_id, github_repository_id, zone_seqs);

ALTER TABLE ONLY scope_vcs_main_states
    ADD CONSTRAINT scope_vcs_main_states_pkey PRIMARY KEY (repo_id, main_oid);

ALTER TABLE ONLY scope_vcs_manifest_chunks
    ADD CONSTRAINT scope_vcs_manifest_chunks_pkey PRIMARY KEY (repo_id, zone_id, chunk_key);

ALTER TABLE ONLY scope_vcs_objects
    ADD CONSTRAINT scope_vcs_objects_pkey PRIMARY KEY (repo_id, zone_id, object_id);

ALTER TABLE ONLY scope_vcs_path_versions
    ADD CONSTRAINT scope_vcs_path_versions_pkey PRIMARY KEY (repo_id, zone_id, path, zone_seq);

ALTER TABLE ONLY scope_vcs_pending_slabs
    ADD CONSTRAINT scope_vcs_pending_slabs_pkey PRIMARY KEY (object_key);

ALTER TABLE ONLY scope_vcs_request_objects
    ADD CONSTRAINT scope_vcs_request_objects_pkey PRIMARY KEY (revision_id, zone_id, object_id);

ALTER TABLE ONLY scope_vcs_request_revisions
    ADD CONSTRAINT scope_vcs_request_revisions_pkey PRIMARY KEY (revision_id);

ALTER TABLE ONLY scope_vcs_slabs
    ADD CONSTRAINT scope_vcs_slabs_pkey PRIMARY KEY (repo_id, zone_id, slab_id);

ALTER TABLE ONLY scope_vcs_upload_tickets
    ADD CONSTRAINT scope_vcs_upload_tickets_pkey PRIMARY KEY (ticket_id);

ALTER TABLE ONLY scope_vcs_zone_frontiers
    ADD CONSTRAINT scope_vcs_zone_frontiers_pkey PRIMARY KEY (repo_id, zone_id);

ALTER TABLE ONLY scope_vcs_zone_manifests
    ADD CONSTRAINT scope_vcs_zone_manifests_pkey PRIMARY KEY (repo_id, zone_id);

ALTER TABLE ONLY scope_repositories
    ADD CONSTRAINT uq_scope_repositories_incarnation UNIQUE (incarnation_id);

CREATE INDEX idx_scope_auth_identities_user ON scope_auth_identities USING btree (user_id);

CREATE INDEX idx_scope_clerk_user_deletions_due ON scope_clerk_user_deletions USING btree (next_attempt_at_unix, clerk_user_id);

CREATE INDEX idx_scope_cli_exchange_grants_user ON scope_cli_exchange_grants USING btree (user_id);

CREATE INDEX idx_scope_cli_session_retired_tokens_session ON scope_cli_session_retired_tokens USING btree (session_id);

CREATE INDEX idx_scope_cli_sessions_user ON scope_cli_sessions USING btree (user_id);

CREATE INDEX idx_scope_dependency_graphs_repo_view_updated ON scope_dependency_graphs USING btree (repo_id, view_id, updated_at_unix DESC);

CREATE INDEX idx_scope_github_check_runs_commit ON scope_github_check_runs USING btree (repo_id, github_repository_id, commit_oid, name, github_check_run_id DESC);

CREATE UNIQUE INDEX idx_scope_github_connections_connected_repository ON scope_github_connections USING btree (github_repository_id) WHERE ((status)::text = 'Connected'::text);

CREATE INDEX idx_scope_github_connections_installation ON scope_github_connections USING btree (installation_id) WHERE ((status)::text = 'Connected'::text);

CREATE INDEX idx_scope_github_issue_imports_due ON scope_github_issue_imports USING btree (next_attempt_at_unix) WHERE ((state)::text = ANY ((ARRAY['queued'::character varying, 'running'::character varying])::text[]));

CREATE INDEX idx_scope_github_pull_requests_due ON scope_github_pull_requests USING btree (next_attempt_at_unix) WHERE ((job_state)::text = ANY ((ARRAY['queued'::character varying, 'running'::character varying])::text[]));

CREATE INDEX idx_scope_github_pull_requests_repository ON scope_github_pull_requests USING btree (github_repository_id, number);

CREATE INDEX idx_scope_github_pull_requests_review_bots_due ON scope_github_pull_requests USING btree (review_bots_due_at_unix) WHERE ((state)::text = 'open'::text);

CREATE INDEX idx_scope_github_pushes_due ON scope_github_pushes USING btree (next_attempt_at_unix) WHERE ((state)::text = ANY (ARRAY[('queued'::character varying)::text, ('running'::character varying)::text]));

CREATE UNIQUE INDEX idx_scope_github_pushes_ref ON scope_github_pushes USING btree (repo_id, ref, sequence);

CREATE INDEX idx_scope_github_pushes_request ON scope_github_pushes USING btree (request_id, sequence DESC);

CREATE UNIQUE INDEX idx_scope_github_review_bots_login ON scope_github_review_bots USING btree (repo_id, lower(login));

CREATE INDEX idx_scope_github_review_imports_due ON scope_github_review_imports USING btree (next_attempt_at_unix);

CREATE INDEX idx_scope_github_run_imports_due ON scope_github_run_imports USING btree (next_attempt_at_unix) WHERE ((state)::text = ANY (ARRAY[('queued'::character varying)::text, ('running'::character varying)::text]));

CREATE INDEX idx_scope_github_skipped_reviews_author ON scope_github_skipped_reviews USING btree (repo_id, github_user_id);

CREATE INDEX idx_scope_github_webhook_deliveries_due ON scope_github_webhook_deliveries USING btree (next_attempt_at_unix);

CREATE INDEX idx_scope_github_workflow_job_log_reads_due ON scope_github_workflow_job_log_reads USING btree (next_attempt_at_unix);

CREATE INDEX idx_scope_github_workflow_job_reads_due ON scope_github_workflow_job_reads USING btree (next_attempt_at_unix);

CREATE INDEX idx_scope_github_workflow_jobs_run ON scope_github_workflow_jobs USING btree (repo_id, github_repository_id, github_run_id, run_attempt);

CREATE INDEX idx_scope_github_workflow_run_reads_due ON scope_github_workflow_run_reads USING btree (next_attempt_at_unix);

CREATE INDEX idx_scope_github_workflow_runs_branch ON scope_github_workflow_runs USING btree (repo_id, github_repository_id, head_branch, head_oid);

CREATE INDEX idx_scope_github_workflow_runs_recent ON scope_github_workflow_runs USING btree (repo_id, github_repository_id, COALESCE(run_started_at_unix, github_updated_at_unix) DESC, github_run_id DESC);

CREATE INDEX idx_scope_github_workflow_runs_retention ON scope_github_workflow_runs USING btree (github_updated_at_unix, github_run_id);

CREATE INDEX idx_scope_github_workflow_runs_workflow_recent ON scope_github_workflow_runs USING btree (repo_id, github_repository_id, workflow_name, COALESCE(run_started_at_unix, github_updated_at_unix) DESC, github_run_id DESC);

CREATE UNIQUE INDEX idx_scope_repositories_owner_name ON scope_repositories USING btree (owner_handle, name);

CREATE INDEX idx_scope_repository_invite_emails_due ON scope_repository_invite_emails USING btree (next_attempt_at_unix, created_at_unix, id) WHERE ((state)::text = 'Queued'::text);

CREATE INDEX idx_scope_repository_invite_emails_invite ON scope_repository_invite_emails USING btree (invite_id, created_at_unix);

CREATE INDEX idx_scope_repository_invite_emails_requester ON scope_repository_invite_emails USING btree (requested_by_user_id, created_at_unix);

CREATE INDEX idx_scope_repository_invite_links_invite ON scope_repository_invite_links USING btree (invite_id);

CREATE INDEX idx_scope_repository_invites_repo_email ON scope_repository_invites USING btree (repo_id, invited_email_normalized);

CREATE INDEX idx_scope_repository_members_user ON scope_repository_members USING btree (user_id);

CREATE INDEX idx_scope_request_attention_queue ON scope_request_attention_states USING btree (user_id, state, snoozed_until_unix, request_id);

CREATE INDEX idx_scope_request_auto_merge_due ON scope_request_auto_merge_intents USING btree (next_attempt_at_unix, created_at_unix, id) WHERE ((status)::text = 'Active'::text);

CREATE INDEX idx_scope_request_auto_merge_repo_actor ON scope_request_auto_merge_intents USING btree (repo_id, actor_user_id) WHERE ((status)::text = 'Active'::text);

CREATE INDEX idx_scope_request_check_evaluations_checks ON scope_request_check_evaluations USING gin (checks jsonb_path_ops);

CREATE INDEX idx_scope_request_check_evaluations_revision ON scope_request_check_evaluations USING btree (request_id, revision_id);

CREATE INDEX idx_scope_request_check_evaluations_tested_oid ON scope_request_check_evaluations USING btree (tested_oid);

CREATE INDEX idx_scope_request_claims_claimer ON scope_request_claims USING btree (claimer_user_id, request_id);

CREATE INDEX idx_scope_request_discussion_replies_chronological ON scope_request_discussion_replies USING btree (discussion_id, "position" DESC);

CREATE UNIQUE INDEX idx_scope_request_discussion_replies_github_client ON scope_request_discussion_replies USING btree (discussion_id, client_reply_id) WHERE (author_github_user_id IS NOT NULL);

CREATE UNIQUE INDEX idx_scope_request_discussions_github_client ON scope_request_discussions USING btree (request_id, client_discussion_id) WHERE (author_github_user_id IS NOT NULL);

CREATE INDEX idx_scope_request_discussions_newest ON scope_request_discussions USING btree (request_id, opened_position DESC, id);

CREATE UNIQUE INDEX idx_scope_request_events_request_position ON scope_request_events USING btree (request_id, "position");

CREATE INDEX idx_scope_request_invitees_user ON scope_request_invitees USING btree (user_id, request_id);

CREATE INDEX idx_scope_request_links_resolved ON scope_request_links USING btree (resolved_request_id);

CREATE INDEX idx_scope_request_ratings_subject ON scope_request_ratings USING btree (subject_user_id, created_at_unix, id);

CREATE INDEX idx_scope_request_revisions_request_position ON scope_request_revisions USING btree (request_id, "position" DESC, id);

CREATE INDEX idx_scope_requests_active_parent ON scope_requests USING btree (repo_id, parent_request_id) WHERE ((base_kind = 'Request'::text) AND (closed_at_unix IS NULL) AND (merged_at_unix IS NULL));

CREATE UNIQUE INDEX idx_scope_requests_ask_number ON scope_requests USING btree (repo_id, ask_number) WHERE (ask_number IS NOT NULL);

CREATE INDEX idx_scope_requests_author ON scope_requests USING btree (author_user_id);

CREATE INDEX idx_scope_requests_close_named_request ON scope_requests USING btree (close_named_request_id) WHERE (close_named_request_id IS NOT NULL);

CREATE INDEX idx_scope_requests_closed_queue ON scope_requests USING btree (repo_id, COALESCE(closed_at_unix, merged_at_unix) DESC, id) WHERE ((closed_at_unix IS NOT NULL) OR (merged_at_unix IS NOT NULL));

CREATE INDEX idx_scope_requests_draft_queue ON scope_requests USING btree (repo_id, updated_at_unix DESC, id) WHERE ((submitted_at_unix IS NULL) AND (closed_at_unix IS NULL) AND (merged_at_unix IS NULL));

CREATE UNIQUE INDEX idx_scope_requests_github_issue ON scope_requests USING btree (repo_id, github_issue_number) WHERE (github_issue_number IS NOT NULL);

CREATE INDEX idx_scope_requests_navigation_children ON scope_requests USING btree (repo_id, parent_request_id, audience, id);

CREATE INDEX idx_scope_requests_open_audience_closed_queue ON scope_requests USING btree (repo_id, COALESCE(closed_at_unix, merged_at_unix) DESC, id) WHERE (is_open_audience AND ((closed_at_unix IS NOT NULL) OR (merged_at_unix IS NOT NULL)));

CREATE INDEX idx_scope_requests_open_audience_open_queue ON scope_requests USING btree (repo_id, submitted_at_unix, id) WHERE (is_open_audience AND (submitted_at_unix IS NOT NULL) AND (closed_at_unix IS NULL) AND (merged_at_unix IS NULL));

CREATE INDEX idx_scope_requests_open_audience_search ON scope_requests USING gin (title public.gin_trgm_ops, description_markdown public.gin_trgm_ops) WHERE is_open_audience;

CREATE INDEX idx_scope_requests_open_queue ON scope_requests USING btree (repo_id, submitted_at_unix, id) WHERE ((submitted_at_unix IS NOT NULL) AND (closed_at_unix IS NULL) AND (merged_at_unix IS NULL));

CREATE INDEX idx_scope_requests_repo_audience_id ON scope_requests USING btree (repo_id, audience, id);

CREATE INDEX idx_scope_requests_repo_id ON scope_requests USING btree (repo_id, id);

CREATE UNIQUE INDEX idx_scope_users_email ON scope_users USING btree (email);

CREATE INDEX idx_scope_vcs_delta_log_change ON scope_vcs_delta_log USING btree (repo_id, change_id);

CREATE INDEX idx_scope_vcs_upload_tickets_expiry ON scope_vcs_upload_tickets USING btree (expires_at_unix);

CREATE INDEX scope_dependency_analysis_jobs_due ON scope_dependency_analysis_jobs USING btree (next_run_at_unix, updated_at_unix, repo_id);

CREATE INDEX scope_request_media_abandoned_objects_cleanup_idx ON scope_request_media_abandoned_objects USING btree (attachment_id, deleted_at_unix);

CREATE INDEX scope_request_media_abandoned_reconcile_idx ON scope_request_media_abandoned_objects USING btree (deleted_at_unix, object_key) WHERE ((deleted_at_unix IS NOT NULL) AND (reconciled_at_unix IS NULL));

CREATE INDEX scope_request_media_attachments_expiry_idx ON scope_request_media_attachments USING btree (upload_expires_at_unix, unbound_expires_at_unix);

CREATE INDEX scope_request_media_attachments_repository_usage_idx ON scope_request_media_attachments USING btree (repository_id, state);

CREATE INDEX scope_request_media_attachments_request_idx ON scope_request_media_attachments USING btree (request_id, id);

CREATE INDEX scope_request_media_bindings_target_idx ON scope_request_media_bindings USING btree (request_id, target_key, attachment_id);

CREATE INDEX scope_request_media_cleanup_claim_idx ON scope_request_media_cleanup_jobs USING btree (state, available_at_unix, lease_expires_at_unix);

CREATE INDEX scope_request_media_cleanup_reconcile_idx ON scope_request_media_cleanup_jobs USING btree (completed_at_unix, attachment_id) WHERE ((state = 'Completed'::text) AND (reconciled_at_unix IS NULL));

CREATE INDEX scope_request_media_processing_claim_idx ON scope_request_media_processing_jobs USING btree (state, available_at_unix, lease_expires_at_unix);

CREATE INDEX scope_request_media_processing_objects_cleanup_idx ON scope_request_media_processing_objects USING btree (state, attachment_id, lease_generation);

CREATE INDEX scope_request_media_processing_objects_reconcile_idx ON scope_request_media_processing_objects USING btree (updated_at_unix, object_key) WHERE ((state = 'Deleted'::text) AND (manifest_id IS NULL) AND (reconciled_at_unix IS NULL));

CREATE INDEX scope_request_revisions_parent ON scope_request_revisions USING btree (request_id, parent_request_id) WHERE (parent_request_id IS NOT NULL);

CREATE INDEX scope_vcs_git_anchors_latest_idx ON scope_vcs_git_anchors USING btree (repo_id, incarnation_id, view_id, repo_seq DESC);

CREATE INDEX scope_vcs_git_anchors_oid_idx ON scope_vcs_git_anchors USING btree (repo_id, incarnation_id, view_id, git_oid);

CREATE INDEX scope_vcs_github_commits_latest_idx ON scope_vcs_github_commits USING btree (repo_id, incarnation_id, github_repository_id, repo_seq DESC);

CREATE INDEX scope_vcs_main_states_latest_idx ON scope_vcs_main_states USING btree (repo_id, repo_seq DESC);

CREATE INDEX scope_vcs_objects_slab_idx ON scope_vcs_objects USING btree (repo_id, zone_id, slab_id) WHERE (slab_id IS NOT NULL);

CREATE UNIQUE INDEX scope_vcs_path_versions_latest_idx ON scope_vcs_path_versions USING btree (repo_id, zone_id, path) WHERE is_latest;

CREATE INDEX scope_vcs_path_versions_object_idx ON scope_vcs_path_versions USING btree (repo_id, zone_id, object_id) WHERE (object_id IS NOT NULL);

CREATE INDEX scope_vcs_path_versions_prunable_idx ON scope_vcs_path_versions USING btree (repo_id, zone_id, zone_seq) WHERE (deleted OR (NOT is_latest));

CREATE INDEX scope_vcs_path_versions_repo_path_latest_idx ON scope_vcs_path_versions USING btree (repo_id, path COLLATE "C") WHERE (is_latest AND (NOT deleted));

CREATE INDEX scope_vcs_path_versions_seq_idx ON scope_vcs_path_versions USING btree (repo_id, zone_id, zone_seq);

CREATE INDEX scope_vcs_pending_slabs_created_idx ON scope_vcs_pending_slabs USING btree (created_at_unix, repo_id);

CREATE INDEX scope_vcs_request_objects_object_idx ON scope_vcs_request_objects USING btree (repo_id, zone_id, object_id);

CREATE INDEX scope_vcs_request_revisions_request_idx ON scope_vcs_request_revisions USING btree (request_id, created_at_unix DESC);

CREATE INDEX scope_vcs_slabs_created_idx ON scope_vcs_slabs USING btree (created_at_unix, repo_id, zone_id, slab_id);

CREATE UNIQUE INDEX uq_scope_request_auto_merge_active ON scope_request_auto_merge_intents USING btree (request_id) WHERE ((status)::text = 'Active'::text);

CREATE TRIGGER scope_request_media_manifest_chunks_immutable BEFORE DELETE OR UPDATE ON scope_request_media_manifest_chunks FOR EACH ROW EXECUTE FUNCTION scope_reject_request_media_manifest_mutation();

CREATE TRIGGER scope_request_media_manifests_immutable BEFORE DELETE OR UPDATE ON scope_request_media_manifests FOR EACH ROW EXECUTE FUNCTION scope_reject_request_media_manifest_mutation();

ALTER TABLE ONLY scope_auth_identities
    ADD CONSTRAINT fk_scope_auth_identities_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_cli_browser_logins
    ADD CONSTRAINT fk_scope_cli_browser_logins_completed_user FOREIGN KEY (completed_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_cli_device_logins
    ADD CONSTRAINT fk_scope_cli_device_logins_completed_user FOREIGN KEY (completed_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_cli_exchange_grants
    ADD CONSTRAINT fk_scope_cli_exchange_grants_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_cli_session_retired_tokens
    ADD CONSTRAINT fk_scope_cli_session_retired_tokens_session FOREIGN KEY (session_id) REFERENCES scope_cli_sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_cli_sessions
    ADD CONSTRAINT fk_scope_cli_sessions_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_imported_comments
    ADD CONSTRAINT fk_scope_github_imported_comments_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_review_bot_statuses
    ADD CONSTRAINT fk_scope_github_review_bot_statuses_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_review_imports
    ADD CONSTRAINT fk_scope_github_review_imports_actor FOREIGN KEY (github_actor_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_github_review_imports
    ADD CONSTRAINT fk_scope_github_review_imports_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_skipped_reviews
    ADD CONSTRAINT fk_scope_github_skipped_reviews_author FOREIGN KEY (github_user_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_github_skipped_reviews
    ADD CONSTRAINT fk_scope_github_skipped_reviews_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repositories
    ADD CONSTRAINT fk_scope_repositories_owner FOREIGN KEY (owner_user_id) REFERENCES scope_users(id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_repository_invites
    ADD CONSTRAINT fk_scope_repository_invites_accepted_user FOREIGN KEY (accepted_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_repository_invites
    ADD CONSTRAINT fk_scope_repository_invites_inviter FOREIGN KEY (invited_by_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repository_invites
    ADD CONSTRAINT fk_scope_repository_invites_repo FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repository_members
    ADD CONSTRAINT fk_scope_repository_members_repo FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repository_members
    ADD CONSTRAINT fk_scope_repository_members_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT fk_scope_request_auto_merge_revision FOREIGN KEY (request_id, revision_id) REFERENCES scope_request_revisions(request_id, id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_discussion_read_states
    ADD CONSTRAINT fk_scope_request_discussion_read_states_discussion FOREIGN KEY (discussion_id) REFERENCES scope_request_discussions(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_discussion_read_states
    ADD CONSTRAINT fk_scope_request_discussion_read_states_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT fk_scope_request_discussion_replies_author FOREIGN KEY (author_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT fk_scope_request_discussion_replies_discussion FOREIGN KEY (discussion_id) REFERENCES scope_request_discussions(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT fk_scope_request_discussion_replies_github_author FOREIGN KEY (author_github_user_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_request_discussion_replies
    ADD CONSTRAINT fk_scope_request_discussion_replies_quoted_reply FOREIGN KEY (reply_to_reply_id) REFERENCES scope_request_discussion_replies(id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_author FOREIGN KEY (author_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_github_author FOREIGN KEY (author_github_user_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_github_resolver FOREIGN KEY (resolved_by_github_user_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_resolver FOREIGN KEY (resolved_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_discussions
    ADD CONSTRAINT fk_scope_request_discussions_revision FOREIGN KEY (request_id, revision_id) REFERENCES scope_request_revisions(request_id, id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_events
    ADD CONSTRAINT fk_scope_request_events_actor FOREIGN KEY (actor_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_events
    ADD CONSTRAINT fk_scope_request_events_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_invitees
    ADD CONSTRAINT fk_scope_request_invitees_inviter FOREIGN KEY (invited_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_invitees
    ADD CONSTRAINT fk_scope_request_invitees_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_invitees
    ADD CONSTRAINT fk_scope_request_invitees_user FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_links
    ADD CONSTRAINT fk_scope_request_links_resolved FOREIGN KEY (resolved_request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_links
    ADD CONSTRAINT fk_scope_request_links_resolving FOREIGN KEY (resolving_request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT fk_scope_request_ratings_rater FOREIGN KEY (rater_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT fk_scope_request_ratings_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_ratings
    ADD CONSTRAINT fk_scope_request_ratings_subject FOREIGN KEY (subject_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT fk_scope_request_revisions_actor FOREIGN KEY (actor_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT fk_scope_request_revisions_parent_revision FOREIGN KEY (parent_request_id, parent_revision_id) REFERENCES scope_request_revisions(request_id, id);

ALTER TABLE ONLY scope_request_revisions
    ADD CONSTRAINT fk_scope_request_revisions_request FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_author FOREIGN KEY (author_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_close_named_request FOREIGN KEY (close_named_request_id) REFERENCES scope_requests(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_closer FOREIGN KEY (closed_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_github_asker FOREIGN KEY (asker_github_user_id) REFERENCES scope_github_accounts(github_user_id) ON DELETE RESTRICT;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_merger FOREIGN KEY (merged_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_native_asker FOREIGN KEY (asker_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_parent_revision FOREIGN KEY (parent_request_id, parent_revision_id) REFERENCES scope_request_revisions(request_id, id);

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT fk_scope_requests_repo FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_dependency_analysis_jobs
    ADD CONSTRAINT scope_dependency_analysis_jobs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_dependency_blob_extractions
    ADD CONSTRAINT scope_dependency_blob_extractions_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_dependency_graphs
    ADD CONSTRAINT scope_dependency_graphs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_dependency_view_jobs
    ADD CONSTRAINT scope_dependency_view_jobs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_check_refreshes
    ADD CONSTRAINT scope_github_check_refreshes_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_check_runs
    ADD CONSTRAINT scope_github_check_runs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_connections
    ADD CONSTRAINT scope_github_connections_connected_by_user_id_fkey FOREIGN KEY (connected_by_user_id) REFERENCES scope_users(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_github_connections
    ADD CONSTRAINT scope_github_connections_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_issue_imports
    ADD CONSTRAINT scope_github_issue_imports_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_pull_requests
    ADD CONSTRAINT scope_github_pull_requests_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_required_checks
    ADD CONSTRAINT scope_github_required_checks_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_review_bots
    ADD CONSTRAINT scope_github_review_bots_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_run_import_counts
    ADD CONSTRAINT scope_github_run_import_counts_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_run_imports
    ADD CONSTRAINT scope_github_run_imports_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_job_log_reads
    ADD CONSTRAINT scope_github_workflow_job_log_reads_github_job_id_fkey FOREIGN KEY (github_job_id) REFERENCES scope_github_workflow_jobs(github_job_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_job_logs
    ADD CONSTRAINT scope_github_workflow_job_logs_github_job_id_fkey FOREIGN KEY (github_job_id) REFERENCES scope_github_workflow_jobs(github_job_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_job_reads
    ADD CONSTRAINT scope_github_workflow_job_reads_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_jobs
    ADD CONSTRAINT scope_github_workflow_jobs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_run_reads
    ADD CONSTRAINT scope_github_workflow_run_reads_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_github_workflow_runs
    ADD CONSTRAINT scope_github_workflow_runs_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repository_invite_emails
    ADD CONSTRAINT scope_repository_invite_emails_invite_id_fkey FOREIGN KEY (invite_id) REFERENCES scope_repository_invites(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_repository_invite_emails
    ADD CONSTRAINT scope_repository_invite_emails_requested_by_user_id_fkey FOREIGN KEY (requested_by_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_repository_invite_links
    ADD CONSTRAINT scope_repository_invite_links_invite_id_fkey FOREIGN KEY (invite_id) REFERENCES scope_repository_invites(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_attention_states
    ADD CONSTRAINT scope_request_attention_states_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_attention_states
    ADD CONSTRAINT scope_request_attention_states_user_id_fkey FOREIGN KEY (user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT scope_request_auto_merge_intents_actor_user_id_fkey FOREIGN KEY (actor_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT scope_request_auto_merge_intents_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT scope_request_auto_merge_intents_repository_incarnation_id_fkey FOREIGN KEY (repository_incarnation_id) REFERENCES scope_repositories(incarnation_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_auto_merge_intents
    ADD CONSTRAINT scope_request_auto_merge_intents_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_check_evaluations
    ADD CONSTRAINT scope_request_check_evaluations_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_claims
    ADD CONSTRAINT scope_request_claims_claimer_user_id_fkey FOREIGN KEY (claimer_user_id) REFERENCES scope_users(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_claims
    ADD CONSTRAINT scope_request_claims_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_media_abandoned_objects
    ADD CONSTRAINT scope_request_media_abandoned_objects_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_bindings
    ADD CONSTRAINT scope_request_media_bindings_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_cleanup_jobs
    ADD CONSTRAINT scope_request_media_cleanup_jobs_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_derivatives
    ADD CONSTRAINT scope_request_media_derivatives_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_derivatives
    ADD CONSTRAINT scope_request_media_derivatives_manifest_id_fkey FOREIGN KEY (manifest_id) REFERENCES scope_request_media_manifests(id);

ALTER TABLE ONLY scope_request_media_manifest_chunks
    ADD CONSTRAINT scope_request_media_manifest_chunks_manifest_id_fkey FOREIGN KEY (manifest_id) REFERENCES scope_request_media_manifests(id);

ALTER TABLE ONLY scope_request_media_manifests
    ADD CONSTRAINT scope_request_media_manifests_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_orphan_cleanup_leases
    ADD CONSTRAINT scope_request_media_orphan_cleanup_leases_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_processing_jobs
    ADD CONSTRAINT scope_request_media_processing_jobs_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_processing_objects
    ADD CONSTRAINT scope_request_media_processing_objects_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_retry_operations
    ADD CONSTRAINT scope_request_media_retry_operations_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_media_upload_parts
    ADD CONSTRAINT scope_request_media_upload_parts_attachment_id_fkey FOREIGN KEY (attachment_id) REFERENCES scope_request_media_attachments(id);

ALTER TABLE ONLY scope_request_revision_diff_files
    ADD CONSTRAINT scope_request_revision_diff_files_revision_id_fkey FOREIGN KEY (revision_id) REFERENCES scope_request_revision_diff_stats(revision_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_request_revision_diff_stats
    ADD CONSTRAINT scope_request_revision_diff_stats_revision_id_fkey FOREIGN KEY (revision_id) REFERENCES scope_request_revisions(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_requests
    ADD CONSTRAINT scope_requests_current_check_evaluation_id_fkey FOREIGN KEY (current_check_evaluation_id) REFERENCES scope_request_check_evaluations(id) ON DELETE SET NULL;

ALTER TABLE ONLY scope_vcs_delta_log
    ADD CONSTRAINT scope_vcs_delta_log_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_git_anchors
    ADD CONSTRAINT scope_vcs_git_anchors_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_github_commits
    ADD CONSTRAINT scope_vcs_github_commits_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_main_states
    ADD CONSTRAINT scope_vcs_main_states_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_manifest_chunks
    ADD CONSTRAINT scope_vcs_manifest_chunks_repo_id_zone_id_fkey FOREIGN KEY (repo_id, zone_id) REFERENCES scope_vcs_zone_manifests(repo_id, zone_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_objects
    ADD CONSTRAINT scope_vcs_objects_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_objects
    ADD CONSTRAINT scope_vcs_objects_repo_id_zone_id_slab_id_fkey FOREIGN KEY (repo_id, zone_id, slab_id) REFERENCES scope_vcs_slabs(repo_id, zone_id, slab_id);

ALTER TABLE ONLY scope_vcs_path_versions
    ADD CONSTRAINT scope_vcs_path_versions_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_request_objects
    ADD CONSTRAINT scope_vcs_request_objects_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_request_objects
    ADD CONSTRAINT scope_vcs_request_objects_revision_id_fkey FOREIGN KEY (revision_id) REFERENCES scope_vcs_request_revisions(revision_id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_request_revisions
    ADD CONSTRAINT scope_vcs_request_revisions_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_request_revisions
    ADD CONSTRAINT scope_vcs_request_revisions_request_id_fkey FOREIGN KEY (request_id) REFERENCES scope_requests(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_request_revisions
    ADD CONSTRAINT scope_vcs_request_revisions_revision_id_fkey FOREIGN KEY (revision_id) REFERENCES scope_request_revisions(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_upload_tickets
    ADD CONSTRAINT scope_vcs_upload_tickets_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_zone_frontiers
    ADD CONSTRAINT scope_vcs_zone_frontiers_repo_id_fkey FOREIGN KEY (repo_id) REFERENCES scope_repositories(id) ON DELETE CASCADE;

ALTER TABLE ONLY scope_vcs_zone_manifests
    ADD CONSTRAINT scope_vcs_zone_manifests_repo_id_zone_id_fkey FOREIGN KEY (repo_id, zone_id) REFERENCES scope_vcs_zone_frontiers(repo_id, zone_id) ON DELETE CASCADE;
