pub(super) const QUEUE_SQL: &str = r#"
WITH facts AS (
    SELECT r.id, r.name, r.ask_number, r.title, r.author_user_id, r.author_role, r.audience,
        r.head_oid, r.base_kind, r.review_base_oid, r.parent_request_id, r.parent_revision_id, r.parent_head_oid, r.base_version, r.main_ancestor_oid, r.stack_status, r.stack_depth, r.pushed_at_unix, r.submitted_at_unix, r.closed_at_unix, r.merged_at_unix,
        r.created_at_unix, r.updated_at_unix, r.activity_version, r.pushed_at_unix IS NOT NULL AS has_pushed_head,
        r.ask_number IS NOT NULL AND r.pushed_at_unix IS NULL AS awaits_change,
        GREATEST(r.updated_at_unix,
            CASE WHEN $3 THEN COALESCE(a.updated_at_unix, 0) ELSE 0 END,
            CASE WHEN $3 AND a.state = 'snoozed' AND a.snoozed_until_unix <= $6
                THEN a.snoozed_until_unix ELSE 0 END
        ) AS request_attention_at_unix,
        CASE WHEN r.submitted_at_unix IS NOT NULL AND NOT $10::boolean
             THEN approach.group_id END AS group_id,
        r.submitted_at_unix IS NULL AND approach.group_id IS NOT NULL AND EXISTS (
            SELECT 1 FROM scope_request_approaches peer
            JOIN scope_requests winner ON winner.id = peer.request_id
            WHERE peer.group_id = approach.group_id AND winner.merged_at_unix IS NOT NULL
        ) AS decided_draft,
        EXISTS (
            SELECT 1 FROM scope_request_invitees i
            WHERE i.request_id = r.id AND i.user_id = $2
        ) AS viewer_is_invitee,
        a.state AS attention_state, a.reason AS attention_reason,
        a.through_activity_version, a.snoozed_until_unix,
        a.updated_at_unix AS attention_updated_at_unix,
        a.revision AS attention_revision,
        c.claimer_user_id, c.claimed_at_unix,
        c.updated_at_unix AS claim_updated_at_unix
    FROM scope_requests r
    LEFT JOIN scope_request_attention_states a
        ON a.request_id = r.id AND a.user_id = $2
    LEFT JOIN scope_request_claims c ON c.request_id = r.id
    LEFT JOIN scope_request_approaches approach
        ON approach.request_id = r.id
    WHERE r.repo_id = $1
      AND {queue_membership}
      AND (
        NOT $10::boolean
        OR r.ask_number = $11::bigint
        OR r.github_issue_number = $12::bigint
        OR (r.ask_number IS NULL AND r.name ILIKE regexp_replace($4::text, '\s+', '-', 'g') ESCAPE '\')
        OR r.title ILIKE $4::text ESCAPE '\'
        OR r.description_markdown ILIKE $4::text ESCAPE '\'
        OR r.ask_text_markdown ILIKE $4::text ESCAPE '\'
      )
), classified AS (
    SELECT facts.*, {queue_placement} AS queue_section
    FROM facts
), decisions AS (
    SELECT classified.*,
        array_agg(id::text) FILTER (WHERE group_id IS NOT NULL) OVER decision AS approach_ids,
        max(title) FILTER (WHERE id = group_id) OVER decision AS approach_title,
        count(*) FILTER (WHERE queue_section <> 'done') OVER decision AS open_approaches,
        max(request_attention_at_unix) OVER decision AS attention_at_unix
    FROM classified
    WINDOW decision AS (
        PARTITION BY coalesce(group_id, id)
        ORDER BY CASE queue_section WHEN 'active' THEN 0 WHEN 'unclaimed' THEN 1
            WHEN 'set_aside' THEN 2 ELSE 3 END,
            (merged_at_unix IS NOT NULL) DESC, (id = group_id) DESC,
            request_attention_at_unix DESC, id
        ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING
    )
)
SELECT queue_section, decided_draft, approach_ids, approach_title, open_approaches, id, name, ask_number, title, author_user_id, author_role, audience, head_oid, base_kind, review_base_oid, parent_request_id, parent_revision_id, parent_head_oid, base_version, main_ancestor_oid, stack_status, stack_depth,
    pushed_at_unix, submitted_at_unix, closed_at_unix, merged_at_unix, created_at_unix, updated_at_unix,
    activity_version, attention_at_unix, has_pushed_head, awaits_change, viewer_is_invitee,
    attention_state,
    attention_reason, through_activity_version, snoozed_until_unix,
    attention_updated_at_unix, attention_revision, claimer_user_id, claimed_at_unix,
    claim_updated_at_unix
FROM (
    SELECT decisions.*,
        row_number() OVER (
            PARTITION BY queue_section ORDER BY attention_at_unix DESC, id ASC
        ) AS section_position
    FROM decisions
    WHERE (approach_ids IS NULL OR approach_ids[1] = id)
      AND queue_section = ANY($5::text[])
      AND ($7::bigint IS NULL OR attention_at_unix < $7 OR (attention_at_unix = $7 AND id > $8))
) positioned
WHERE section_position <= $9
ORDER BY section_position
"#;
