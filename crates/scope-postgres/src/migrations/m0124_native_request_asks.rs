use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0124_native_request_asks"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                ALTER TABLE scope_requests
                    ADD COLUMN ask_number bigint,
                    ADD COLUMN asker_user_id character varying,
                    ADD CONSTRAINT fk_scope_requests_native_asker
                        FOREIGN KEY (asker_user_id)
                        REFERENCES scope_users(id) ON DELETE SET NULL,
                    ALTER COLUMN name DROP NOT NULL,
                    ALTER COLUMN head_oid DROP NOT NULL,
                    ALTER COLUMN main_ancestor_oid DROP NOT NULL,
                    ALTER COLUMN review_base_oid DROP NOT NULL,
                    ALTER COLUMN base_kind DROP NOT NULL,
                    ALTER COLUMN base_version DROP NOT NULL,
                    ALTER COLUMN stack_status DROP NOT NULL,
                    ALTER COLUMN stack_depth DROP NOT NULL,
                    DROP CONSTRAINT scope_request_ask,
                    DROP CONSTRAINT scope_request_close_reason,
                    DROP CONSTRAINT scope_request_submission_coherence;

                WITH reserved AS (
                    SELECT repo_id,
                           COALESCE(
                               MAX(
                                   CASE
                                       WHEN name ~ '^r-[1-9][0-9]{0,18}$'
                                        AND substring(name from 3)::numeric <= 9223372036854775807
                                       THEN substring(name from 3)::bigint
                                       ELSE 0
                                   END
                               ),
                               0
                           ) AS highest_branch_number
                    FROM scope_requests
                    GROUP BY repo_id
                ),
                numbered AS (
                    SELECT request.id,
                           COALESCE(reserved.highest_branch_number, 0) + row_number() OVER (
                               PARTITION BY request.repo_id
                               ORDER BY request.asked_at_unix, request.github_issue_number, request.id
                           ) AS ask_number
                    FROM scope_requests request
                    LEFT JOIN reserved ON reserved.repo_id = request.repo_id
                    WHERE request.github_issue_number IS NOT NULL
                )
                UPDATE scope_requests request
                SET ask_number = numbered.ask_number
                FROM numbered
                WHERE numbered.id = request.id;

                UPDATE scope_requests
                SET name = NULL,
                    head_oid = NULL,
                    main_ancestor_oid = NULL,
                    review_base_oid = NULL,
                    base_kind = NULL,
                    base_version = NULL,
                    stack_status = NULL,
                    stack_depth = NULL,
                    current_check_evaluation_id = NULL
                WHERE github_issue_number IS NOT NULL
                  AND name = 'gh-' || github_issue_number
                  AND pushed_at_unix IS NULL
                  AND submitted_at_unix IS NULL;

                ALTER TABLE scope_requests
                    ADD CONSTRAINT scope_request_change CHECK (
                        (
                            name IS NULL
                            AND head_oid IS NULL
                            AND main_ancestor_oid IS NULL
                            AND review_base_oid IS NULL
                            AND base_kind IS NULL
                            AND base_version IS NULL
                            AND stack_status IS NULL
                            AND stack_depth IS NULL
                            AND parent_request_id IS NULL
                            AND parent_revision_id IS NULL
                            AND parent_head_oid IS NULL
                            AND pushed_at_unix IS NULL
                            AND current_check_evaluation_id IS NULL
                            AND submitted_at_unix IS NULL
                            AND ask_number IS NOT NULL
                        )
                        OR (
                            name IS NOT NULL
                            AND head_oid IS NOT NULL
                            AND length(head_oid) > 0
                            AND main_ancestor_oid IS NOT NULL
                            AND length(main_ancestor_oid) > 0
                            AND review_base_oid IS NOT NULL
                            AND length(review_base_oid) > 0
                            AND base_kind IS NOT NULL
                            AND base_version IS NOT NULL
                            AND base_version > 0
                            AND stack_status IS NOT NULL
                            AND stack_depth IS NOT NULL
                        )
                    ),
                    ADD CONSTRAINT scope_request_ask CHECK (
                        (
                            ask_number IS NULL
                            AND asker_user_id IS NULL
                            AND asker_github_user_id IS NULL
                            AND github_issue_number IS NULL
                            AND ask_source_url IS NULL
                            AND ask_text_markdown IS NULL
                            AND asked_at_unix IS NULL
                        )
                        OR (
                            ask_number IS NOT NULL
                            AND ask_number > 0
                            AND ask_text_markdown IS NOT NULL
                            AND asked_at_unix IS NOT NULL
                            AND asked_at_unix >= 0
                            AND asked_at_unix <= created_at_unix
                            AND (
                                (
                                    asker_github_user_id IS NULL
                                    AND github_issue_number IS NULL
                                    AND ask_source_url IS NULL
                                )
                                OR (
                                    asker_user_id IS NULL
                                    AND asker_github_user_id IS NOT NULL
                                    AND github_issue_number IS NOT NULL
                                    AND github_issue_number > 0
                                    AND ask_source_url IS NOT NULL
                                    AND length(btrim(ask_source_url)) > 0
                                )
                            )
                        )
                    ),
                    ADD CONSTRAINT scope_request_close_reason CHECK (
                        (
                            close_reason IS NULL
                            OR (
                                close_reason IS NOT NULL
                                AND close_reason IN ('completed', 'not_planned', 'duplicate')
                                AND closed_at_unix IS NOT NULL
                            )
                        )
                        AND (
                            closed_at_unix IS NULL
                            OR submitted_at_unix IS NOT NULL
                            OR (ask_number IS NOT NULL AND close_reason IS NOT NULL)
                        )
                    ),
                    ADD CONSTRAINT scope_request_submission_coherence CHECK (
                        (closed_at_unix IS NULL OR merged_at_unix IS NULL)
                        AND (closed_at_unix IS NOT NULL OR closed_by_user_id IS NULL)
                        AND (
                            (submitted_at_unix IS NULL AND merged_at_unix IS NULL)
                            OR (
                                submitted_at_unix IS NOT NULL
                                AND (closed_at_unix IS NULL OR closed_at_unix >= submitted_at_unix)
                                AND (merged_at_unix IS NULL OR merged_at_unix >= submitted_at_unix)
                            )
                        )
                    );

                CREATE UNIQUE INDEX idx_scope_requests_ask_number
                    ON scope_requests (repo_id, ask_number)
                    WHERE ask_number IS NOT NULL;
                "#,
            )
            .await?;
        Ok(())
    }
}
