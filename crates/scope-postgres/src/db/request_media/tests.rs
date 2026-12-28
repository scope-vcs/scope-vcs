use super::*;
use crate::db::sql::{PgConnExt, RowExt};
use crate::db::test_support::{ready_repository, test_user};
use crate::{
    db::{CatalogFixture, MetadataStore, TestDatabaseTarget},
    error::{PostgresError, PostgresErrorKind},
};
use scope_domain::{
    requests::{
        RequestActorRole, StartRequestInput,
        attachments::{
            RequestAttachmentImageMetadata, RequestAttachmentLimits, RequestAttachmentPartReceipt,
            RequestAttachmentProcessingLane, RequestAttachmentSource, RequestAttachmentStagedPart,
            RequestAttachmentTarget,
        },
    },
    views::ViewId,
};

const OWNER_ID: &str = "media_owner";
const SOURCE_SHA256: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Fixture {
    store: MetadataStore,
    repository_id: String,
}

fn fixture() -> Fixture {
    let target = TestDatabaseTarget::required().unwrap();
    let store = MetadataStore::connect_fresh_for_tests(&target).unwrap();
    let owner = test_user(OWNER_ID, "media-owner");
    let repository = ready_repository(&owner, "media", "repoi_media_tests");
    let repository_id = repository.record.id.clone();
    let mut catalog = CatalogFixture::default();
    catalog.users.insert(owner.id.clone(), owner);
    catalog
        .repositories
        .insert(repository_id.clone(), repository);
    store.admin().seed_catalog_for_tests(catalog).unwrap();
    Fixture {
        store,
        repository_id,
    }
}

async fn start_request(fixture: &Fixture, request_id: &str, name: &str, now_unix: u64) {
    fixture
        .store
        .requests()
        .start_request(StartRequestInput {
            id: request_id.to_string(),
            repo_id: fixture.repository_id.clone(),
            name: name.to_string(),
            author_user_id: OWNER_ID.to_string(),
            title: Some(format!("Request {name}")),
            description_markdown: None,
            author_role: RequestActorRole::Owner,
            author_view: ViewId::parse("private").unwrap(),
            view: ViewId::parse("public").unwrap(),
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: "base".to_string(),
            },
            main_ancestor_oid: "base".to_string(),
            event_id: format!("event_start_{request_id}"),
            now_unix,
        })
        .await
        .unwrap();
}

async fn prepare_attachment(
    fixture: &Fixture,
    request_id: &str,
    attachment_id: &str,
    now_unix: u64,
) -> Result<PreparedRequestAttachment, PostgresError> {
    fixture
        .store
        .media()
        .prepare_request_attachment(PrepareRequestAttachmentCommand {
            attachment_id: attachment_id.to_string(),
            upload_id: format!("upload_{attachment_id}"),
            operation_id: format!("operation_{attachment_id}"),
            request_id: request_id.to_string(),
            actor_user_id: OWNER_ID.to_string(),
            target: RequestAttachmentTarget::Description,
            filename: format!("{attachment_id}.png"),
            declared_media_type: "image/png".into(),
            size_bytes: 4,
            sha256: SOURCE_SHA256.to_string(),
            now_unix,
        })
        .await
}

fn png_source() -> RequestAttachmentSource {
    RequestAttachmentSource {
        detected_media_type: "image/png".to_string(),
        size_bytes: 4,
        sha256: SOURCE_SHA256.to_string(),
        image: Some(RequestAttachmentImageMetadata {
            width: 1,
            height: 1,
        }),
        video: None,
    }
}

fn part(attachment_id: &str, suffix: &str) -> RequestAttachmentStagedPart {
    RequestAttachmentStagedPart {
        receipt: RequestAttachmentPartReceipt {
            part_number: 1,
            size_bytes: 4,
            sha256: SOURCE_SHA256.to_string(),
        },
        object_key: format!("media/v1/staged/{attachment_id}/{suffix}"),
    }
}

async fn upload_attachment(
    fixture: &Fixture,
    request_id: &str,
    attachment_id: &str,
    now_unix: u64,
) {
    let prepared = prepare_attachment(fixture, request_id, attachment_id, now_unix)
        .await
        .unwrap();
    let stored_part = part(attachment_id, "part-1");
    let upload = Upload::new(fixture, attachment_id, &prepared.upload_id);
    let token = format!("write_{attachment_id}");
    assert_eq!(
        upload
            .reserve(stored_part.clone(), &token, now_unix + 1, now_unix + 10)
            .await,
        ReserveUploadPartResult::Write(stored_part.clone())
    );
    assert_eq!(
        upload
            .store(&stored_part.object_key, &token, now_unix + 2)
            .await,
        StorePartResult::Recorded
    );
    fixture
        .store
        .media()
        .finish_request_attachment_upload(FinishRequestAttachmentUploadCommand {
            request_id: request_id.to_string(),
            attachment_id: attachment_id.to_string(),
            upload_id: prepared.upload_id,
            actor_user_id: OWNER_ID.to_string(),
            parts: vec![stored_part.receipt],
            now_unix: now_unix + 3,
        })
        .await
        .unwrap();
}

struct Upload<'a> {
    fixture: &'a Fixture,
    session: AttachmentUploadSession<'a>,
}

impl<'a> Upload<'a> {
    fn new(fixture: &'a Fixture, attachment_id: &'a str, upload_id: &'a str) -> Self {
        let session = AttachmentUploadSession {
            attachment_id,
            upload_id,
            uploader_user_id: OWNER_ID,
        };
        Self { fixture, session }
    }

    async fn reserve(
        &self,
        part: RequestAttachmentStagedPart,
        token: &str,
        now_unix: u64,
        expires_at_unix: u64,
    ) -> ReserveUploadPartResult {
        let media = self.fixture.store.media();
        media
            .reserve_upload_part(self.session, part, token, now_unix, expires_at_unix)
            .await
            .unwrap()
    }

    async fn store(&self, object_key: &str, token: &str, now_unix: u64) -> StorePartResult {
        let media = self.fixture.store.media();
        media
            .mark_upload_part_stored(self.session, 1, object_key, token, now_unix)
            .await
            .unwrap()
    }
}

fn attachment_markdown(attachment_id: &str) -> String {
    format!("![attachment](/request-attachments/{attachment_id})")
}

#[tokio::test]
async fn upload_part_reservation_is_idempotent_and_fences_expired_writers() {
    let fixture = fixture();
    start_request(&fixture, "lease_request", "lease-request", 1).await;
    let prepared = prepare_attachment(&fixture, "lease_request", "lease_attachment", 10)
        .await
        .unwrap();
    let first = part("lease_attachment", "first");
    let replacement = part("lease_attachment", "replacement");
    let upload = Upload::new(&fixture, "lease_attachment", &prepared.upload_id);

    assert_eq!(
        upload.reserve(first.clone(), "first-token", 11, 20).await,
        ReserveUploadPartResult::Write(first.clone())
    );
    assert_eq!(
        upload
            .reserve(replacement.clone(), "competing-token", 12, 21)
            .await,
        ReserveUploadPartResult::Busy
    );
    assert_eq!(
        upload
            .reserve(replacement.clone(), "replacement-token", 20, 30)
            .await,
        ReserveUploadPartResult::Write(replacement.clone())
    );
    assert_eq!(
        upload.store(&first.object_key, "first-token", 21).await,
        StorePartResult::WriteLeaseLost
    );
    assert_eq!(
        upload
            .store(&replacement.object_key, "replacement-token", 21)
            .await,
        StorePartResult::Recorded
    );
    assert_eq!(
        upload
            .store(&replacement.object_key, "replacement-token", 22)
            .await,
        StorePartResult::AlreadyRecorded(replacement.clone())
    );
    let ignored = part("lease_attachment", "ignored-after-store");
    assert_eq!(
        upload.reserve(ignored, "ignored-token", 22, 31).await,
        ReserveUploadPartResult::Stored(replacement)
    );

    let abandoned = fixture
        .store
        .db
        .pg_one(
            "SELECT object_key FROM scope_request_media_abandoned_objects WHERE attachment_id = $1",
            ["lease_attachment".into()],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        abandoned.col::<String>("object_key").unwrap(),
        first.object_key
    );
}

#[tokio::test]
async fn replacing_description_attachments_frees_upload_slots_before_cleanup() {
    let fixture = fixture();
    let request_id = "proof_request";
    start_request(&fixture, request_id, "proof-request", 1).await;
    let limits = RequestAttachmentLimits::default();
    let mut screenshots = Vec::new();
    for index in 0..limits.max_attachments_per_content {
        let id = format!("screenshot_{index}");
        upload_attachment(&fixture, request_id, &id, 10).await;
        screenshots.push(attachment_markdown(&id));
    }
    let error = prepare_attachment(&fixture, request_id, "overflow", 15)
        .await
        .unwrap_err();
    assert_eq!(error.kind, PostgresErrorKind::InvalidInput);

    let edit = async |before: &str, after: &str, now_unix: u64| {
        crate::db::test_support::request_fixtures::identity_edited(
            &fixture.store.requests(),
            scope_domain::requests::EditRequestIdentityInput {
                request_id: request_id.into(),
                actor_user_id: OWNER_ID.into(),
                event_id: format!("event_edit_{now_unix}"),
                title: None,
                description_markdown: Some(after.into()),
                expected_description_markdown: Some(before.into()),
                now_unix,
            },
        )
        .await;
    };
    let original = screenshots.join("\n");
    edit("", &original, 20).await;
    upload_attachment(&fixture, request_id, "replacement", 30).await;
    let replacement = attachment_markdown("replacement");
    edit(&original, &replacement, 40).await;

    upload_attachment(&fixture, request_id, "next", 50).await;
    edit(
        &replacement,
        &format!("{}\n{}", screenshots[0], attachment_markdown("next")),
        60,
    )
    .await;
    let expired = fixture
        .store
        .media()
        .enqueue_expired_attachment_cleanup(40 + limits.unbound_attachment_ttl_seconds)
        .await
        .unwrap();
    assert_eq!(expired as usize, screenshots.len() - 1);
}

#[tokio::test]
async fn cross_request_binding_rejection_rolls_back_identity_event_and_prior_binding() {
    let fixture = fixture();
    start_request(&fixture, "binding_request", "binding-request", 1).await;
    start_request(&fixture, "other_request", "other-request", 2).await;
    upload_attachment(&fixture, "binding_request", "binding_attachment", 10).await;
    upload_attachment(&fixture, "other_request", "other_attachment", 20).await;

    let original_markdown = attachment_markdown("binding_attachment");
    crate::db::test_support::request_fixtures::identity_edited(
        &fixture.store.requests(),
        scope_domain::requests::EditRequestIdentityInput {
            request_id: "binding_request".to_string(),
            actor_user_id: OWNER_ID.to_string(),
            event_id: "event_bind_original".to_string(),
            title: None,
            description_markdown: Some(original_markdown.clone()),
            expected_description_markdown: Some(String::new()),
            now_unix: 30,
        },
    )
    .await;

    let tx = fixture
        .store
        .requests()
        .begin_request("binding_request", OWNER_ID)
        .await
        .unwrap();
    let mutation = scope_domain::requests::edit_request_identity(
        tx.request().clone(),
        tx.actor(),
        false,
        scope_domain::requests::EditRequestIdentityInput {
            request_id: "binding_request".to_string(),
            actor_user_id: OWNER_ID.to_string(),
            event_id: "event_invalid_cross_request".to_string(),
            title: Some("This must roll back".to_string()),
            description_markdown: Some(attachment_markdown("other_attachment")),
            expected_description_markdown: Some(original_markdown.clone()),
            now_unix: 31,
        },
    )
    .unwrap();
    let error = tx
        .save_identity_edit(
            &mutation,
            Some(&attachment_markdown("other_attachment")),
            31,
        )
        .await
        .unwrap_err();
    drop(tx);
    assert_eq!(error.kind, PostgresErrorKind::PermissionDenied);
    assert!(error.message.contains("belongs to another request"));

    let request = fixture
        .store
        .requests()
        .request_for_tests("binding_request")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.title, "Request binding-request");
    assert_eq!(request.description_markdown, original_markdown);
    assert!(
        fixture
            .store
            .requests()
            .request_events_for_tests()
            .await
            .unwrap()
            .iter()
            .all(|event| event.id != "event_invalid_cross_request")
    );
    assert_eq!(
        super::persistence::bindings_for_attachment(
            fixture.store.db.as_ref(),
            "binding_attachment",
        )
        .await
        .unwrap()
        .len(),
        1
    );
    assert!(
        super::persistence::bindings_for_attachment(fixture.store.db.as_ref(), "other_attachment",)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn processing_lease_takeover_orphans_old_output_and_fences_stale_completion() {
    let fixture = fixture();
    start_request(&fixture, "processing_request", "processing-request", 1).await;
    upload_attachment(&fixture, "processing_request", "processing_attachment", 10).await;

    let (first_lease, _) = fixture
        .store
        .media()
        .claim_processing_job(
            RequestAttachmentProcessingLane::General,
            "first-processing-token",
            20,
            30,
        )
        .await
        .unwrap()
        .unwrap();
    let old_output_key = "media/v1/staged/processing_attachment/old-output";
    assert_eq!(
        fixture
            .store
            .media()
            .reserve_processing_object_key(
                "processing_attachment",
                &first_lease.lease_token,
                first_lease.lease_generation,
                old_output_key,
                21,
            )
            .await
            .unwrap(),
        MediaLeaseMutation::Applied(())
    );

    let (replacement_lease, _) = fixture
        .store
        .media()
        .claim_processing_job(
            RequestAttachmentProcessingLane::General,
            "replacement-processing-token",
            30,
            40,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        replacement_lease.lease_generation,
        first_lease.lease_generation + 1
    );
    let source = png_source();
    assert!(matches!(
        fixture
            .store
            .media()
            .complete_processing_job(CompleteRequestAttachmentProcessingCommand {
                attachment_id: "processing_attachment".to_string(),
                lease_token: first_lease.lease_token,
                lease_generation: first_lease.lease_generation,
                source,
                derivatives: Vec::new(),
                now_unix: 31,
            })
            .await
            .unwrap(),
        MediaLeaseMutation::LeaseLost
    ));

    let old_output = fixture
        .store
        .db
        .pg_one(
            "SELECT state FROM scope_request_media_processing_objects WHERE object_key = $1",
            [old_output_key.into()],
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old_output.col::<String>("state").unwrap(), "Orphaned");
}
