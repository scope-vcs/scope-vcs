use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0135_zones_and_views"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE FUNCTION scope_m0135_zoned_views(legacy jsonb) RETURNS jsonb
                LANGUAGE sql IMMUTABLE AS $$
                    WITH RECURSIVE definitions AS (
                        SELECT definition, position
                        FROM jsonb_array_elements(legacy) WITH ORDINALITY AS listed(definition, position)
                    ),
                    reach(view_id, zone) AS (
                        SELECT definition->>'id', definition->>'id'
                        FROM definitions
                        WHERE jsonb_typeof(definition->'includes') = 'array'
                        UNION
                        SELECT reach.view_id, included.zone
                        FROM reach
                        JOIN definitions ON definitions.definition->>'id' = reach.zone
                        CROSS JOIN LATERAL jsonb_array_elements_text(
                            CASE
                                WHEN jsonb_typeof(definitions.definition->'includes') = 'array'
                                THEN definitions.definition->'includes'
                                ELSE '[]'::jsonb
                            END
                        ) AS included(zone)
                    )
                    SELECT jsonb_build_object(
                        'zones',
                        COALESCE(
                            (SELECT jsonb_agg(definition->'id' ORDER BY position) FROM definitions),
                            '[]'::jsonb
                        ),
                        'views',
                        COALESCE((
                            SELECT jsonb_agg(
                                (definition - 'includes') || jsonb_build_object(
                                    'zones',
                                    CASE
                                        WHEN jsonb_typeof(definition->'includes') = 'array'
                                        THEN (
                                            SELECT jsonb_agg(reach.zone ORDER BY reach.zone COLLATE "C")
                                            FROM reach
                                            WHERE reach.view_id = definition->>'id'
                                        )
                                        ELSE definition->'includes'
                                    END
                                )
                                ORDER BY position
                            )
                            FROM definitions
                        ), '[]'::jsonb)
                    )
                $$;

                CREATE FUNCTION scope_m0135_zoned_rules(rules jsonb) RETURNS jsonb
                LANGUAGE sql IMMUTABLE AS $$
                    SELECT COALESCE(
                        jsonb_agg(
                            CASE
                                WHEN jsonb_typeof(rule) = 'object' AND rule->'view' IS NOT NULL
                                THEN (rule - 'view') || jsonb_build_object('zone', rule->'view')
                                ELSE rule
                            END
                            ORDER BY position
                        ),
                        '[]'::jsonb
                    )
                    FROM jsonb_array_elements(rules) WITH ORDINALITY AS listed(rule, position)
                $$;

                UPDATE scope_repositories
                SET repo_config = (repo_config - 'views')
                    || scope_m0135_zoned_views(repo_config->'views')
                    || jsonb_build_object(
                        'version', 5,
                        'files', CASE
                            WHEN jsonb_typeof(repo_config #> '{files,rules}') = 'array'
                            THEN jsonb_set(
                                repo_config->'files',
                                '{rules}',
                                scope_m0135_zoned_rules(repo_config #> '{files,rules}')
                            )
                            ELSE repo_config->'files'
                        END
                    )
                WHERE repo_config->'version' = '4'::jsonb
                  AND jsonb_typeof(repo_config->'views') = 'array';

                UPDATE scope_repositories
                SET policy = jsonb_set(policy, '{rules}', scope_m0135_zoned_rules(policy->'rules'))
                WHERE jsonb_typeof(policy->'rules') = 'array';

                ALTER TABLE scope_visibility_change_sets
                    DROP CONSTRAINT scope_visibility_change_set_views;

                UPDATE scope_visibility_change_sets
                SET views_before = scope_m0135_zoned_views(views_before),
                    views_after = scope_m0135_zoned_views(views_after)
                WHERE jsonb_typeof(views_before) = 'array'
                  AND jsonb_typeof(views_after) = 'array';

                ALTER TABLE scope_visibility_change_sets
                    ADD CONSTRAINT scope_visibility_change_set_views CHECK (
                        ((views_before IS NULL) = (views_after IS NULL))
                        AND (
                            (views_before IS NULL)
                            OR (
                                (jsonb_typeof(views_before) = 'object'::text)
                                AND (jsonb_typeof(views_after) = 'object'::text)
                            )
                        )
                    );

                ALTER TABLE scope_projection_read_models
                    DROP CONSTRAINT scope_projection_read_model_views;

                DELETE FROM scope_repository_history_entries;
                DELETE FROM scope_repository_history_payloads;
                DELETE FROM scope_projection_read_models;

                ALTER TABLE scope_projection_read_models
                    ADD CONSTRAINT scope_projection_read_model_views CHECK (
                        (jsonb_typeof(views) = 'object'::text)
                        AND (jsonb_typeof(views->'zones') = 'array'::text)
                        AND (jsonb_array_length(views->'zones') > 0)
                        AND (jsonb_typeof(views->'views') = 'array'::text)
                        AND (jsonb_array_length(views->'views') > 0)
                    );

                DROP FUNCTION scope_m0135_zoned_views(jsonb);
                DROP FUNCTION scope_m0135_zoned_rules(jsonb);
                "#,
            )
            .await?;
        crate::db::repository_rows::fold_stale_projection_read_models(manager.get_connection())
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))
    }
}
