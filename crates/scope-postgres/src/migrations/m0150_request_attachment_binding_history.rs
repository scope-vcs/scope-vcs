use sea_orm::{ConnectionTrait, DbErr};
use sea_orm_migration::{MigrationName, MigrationTrait, SchemaManager};

pub(super) struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &str {
        "m0150_request_attachment_binding_history"
    }
}

#[sea_orm_migration::async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Uploads expired seven days after completion. Binding cleared the deadline
        // and removing a binding restarted it. Keep ambiguous same-second drafts counted.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE scope_request_media_attachments
                    ADD COLUMN has_been_bound boolean NOT NULL DEFAULT false;

                 UPDATE scope_request_media_attachments attachment
                 SET has_been_bound = true
                 FROM scope_request_media_manifests original
                 WHERE attachment.original_manifest_id = original.id
                   AND (attachment.unbound_expires_at_unix IS NULL
                        OR attachment.unbound_expires_at_unix > original.completed_at_unix + 604800);

                 CREATE FUNCTION scope_record_request_media_binding() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN
                     UPDATE scope_request_media_attachments
                     SET has_been_bound = true, unbound_expires_at_unix = NULL
                     WHERE id = NEW.attachment_id;
                     RETURN NEW;
                 END
                 $$;

                 CREATE TRIGGER scope_request_media_binding_inserted
                     AFTER INSERT ON scope_request_media_bindings
                     FOR EACH ROW EXECUTE FUNCTION scope_record_request_media_binding();",
            )
            .await?;
        Ok(())
    }
}
