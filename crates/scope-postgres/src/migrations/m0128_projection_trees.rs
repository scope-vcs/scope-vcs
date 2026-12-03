use sea_orm::ConnectionTrait;
use sea_orm_migration::{DbErr, MigrationName, MigrationTrait, SchemaManager};

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0128_projection_trees"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
                CREATE TABLE scope_projection_trees (
                    repo_id character varying NOT NULL,
                    audience character varying NOT NULL,
                    path_key character varying NOT NULL,
                    path character varying NOT NULL,
                    entries bytea NOT NULL,
                    CONSTRAINT scope_projection_trees_pkey
                        PRIMARY KEY (repo_id, audience, path_key),
                    CONSTRAINT fk_scope_projection_trees_read_model
                        FOREIGN KEY (repo_id, audience)
                        REFERENCES scope_projection_read_models(repo_id, audience)
                        ON DELETE CASCADE
                );
                ALTER TABLE scope_projection_read_models
                    ADD COLUMN root_tree_oid character varying;
                "#,
            )
            .await?;
        crate::db::repository_rows::fold_stale_projection_read_models(manager.get_connection())
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))
    }
}
