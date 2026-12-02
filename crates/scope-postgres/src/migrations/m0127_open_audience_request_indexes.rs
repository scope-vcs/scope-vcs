use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0127_open_audience_request_indexes"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                WITH full_views AS (
                    SELECT repo.id,
                           (
                               SELECT view->>'id'
                               FROM jsonb_array_elements(repo.repo_config->'views') view
                               WHERE view->'includes' = '"all"'::jsonb
                           ) AS full_view
                    FROM scope_repositories repo
                    WHERE repo.repo_config->'version' = '3'::jsonb
                )
                UPDATE scope_repositories repo
                SET repo_config = repo.repo_config || jsonb_build_object(
                    'version', 4,
                    'files', jsonb_build_object('default', full_views.full_view)
                        || COALESCE(repo.repo_config->'files', '{}'::jsonb),
                    'history', jsonb_build_object(
                        'rewrites',
                        COALESCE((
                            SELECT jsonb_agg(
                                CASE
                                    WHEN rewrite->'action' = '"redact-public-history"'::jsonb
                                    THEN rewrite || jsonb_build_object(
                                        'action',
                                        jsonb_build_object('kind', 'redact-history', 'to', full_views.full_view)
                                    )
                                    ELSE rewrite
                                END
                                ORDER BY position
                            )
                            FROM jsonb_array_elements(
                                COALESCE(repo.repo_config #> '{history,rewrites}', '[]'::jsonb)
                            ) WITH ORDINALITY AS rewrites(rewrite, position)
                        ), '[]'::jsonb)
                    )
                )
                FROM full_views
                WHERE full_views.id = repo.id;

                ALTER TABLE scope_requests
                    ADD COLUMN is_open_audience boolean NOT NULL DEFAULT false;

                UPDATE scope_requests request
                SET is_open_audience = true
                FROM scope_repositories repo
                WHERE repo.id = request.repo_id
                  AND EXISTS (
                      SELECT 1
                      FROM jsonb_array_elements(repo.repo_config->'views') view
                      WHERE view->>'readers' = 'anyone'
                        AND view->>'id' = request.audience
                  );

                DROP INDEX idx_scope_requests_public_open_queue;
                DROP INDEX idx_scope_requests_public_closed_queue;
                DROP INDEX idx_scope_requests_public_search;

                CREATE INDEX idx_scope_requests_open_audience_open_queue
                    ON scope_requests (repo_id, submitted_at_unix, id)
                    WHERE is_open_audience
                      AND submitted_at_unix IS NOT NULL
                      AND closed_at_unix IS NULL
                      AND merged_at_unix IS NULL;

                CREATE INDEX idx_scope_requests_open_audience_closed_queue
                    ON scope_requests (repo_id, COALESCE(closed_at_unix, merged_at_unix) DESC, id)
                    WHERE is_open_audience
                      AND (closed_at_unix IS NOT NULL OR merged_at_unix IS NOT NULL);

                CREATE INDEX idx_scope_requests_open_audience_search
                    ON scope_requests
                    USING gin (title public.gin_trgm_ops, description_markdown public.gin_trgm_ops)
                    WHERE is_open_audience;
                "#,
            )
            .await?;
        Ok(())
    }
}
