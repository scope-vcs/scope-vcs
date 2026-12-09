use super::*;
use crate::requests::fixtures::{open_request, owner_actor};

fn prepared() -> RequestAttachment {
    validate_prepare_attachment(
        &open_request(),
        owner_actor(),
        PrepareRequestAttachmentInput {
            attachment_id: "att_1".into(),
            repository_id: "repo_1".into(),
            request_id: "req_1".into(),
            uploader_user_id: "user_1".into(),
            upload_id: "upload_1".into(),
            operation_id: "operation_1".into(),
            target: RequestAttachmentTarget::Description,
            filename: "proof.png".into(),
            declared_media_type: "image/png".into(),
            size_bytes: 10,
            sha256: "a".repeat(64),
            target_attachment_count: 0,
            request_source_bytes: 0,
            repository_reserved_bytes: 0,
            now_unix: 10,
        },
    )
    .unwrap()
    .attachment
}

fn uploaded() -> RequestAttachment {
    finish_attachment_upload(
        &prepared(),
        "user_1",
        "upload_1",
        &[RequestAttachmentPartReceipt {
            part_number: 1,
            size_bytes: 10,
            sha256: "b".repeat(64),
        }],
        RequestAttachmentStoredObject {
            object_key: "originals/att_1/manifest".into(),
            size_bytes: 10,
            sha256: "a".repeat(64),
        },
        11,
    )
    .unwrap()
}

fn source(
    detected_media_type: &str,
    image: Option<RequestAttachmentImageMetadata>,
    video: Option<RequestAttachmentVideoMetadata>,
) -> RequestAttachmentSource {
    RequestAttachmentSource {
        detected_media_type: detected_media_type.into(),
        size_bytes: 10,
        sha256: "a".repeat(64),
        image,
        video,
    }
}

#[test]
fn prepare_enforces_media_and_aggregate_limits() {
    let mut input = PrepareRequestAttachmentInput {
        attachment_id: "att_1".into(),
        repository_id: "repo_1".into(),
        request_id: "req_1".into(),
        uploader_user_id: "user_1".into(),
        upload_id: "upload_1".into(),
        operation_id: "operation_1".into(),
        target: RequestAttachmentTarget::Description,
        filename: "huge.png".into(),
        declared_media_type: "image/png".into(),
        size_bytes: 26 * 1024 * 1024,
        sha256: "a".repeat(64),
        target_attachment_count: 0,
        request_source_bytes: 0,
        repository_reserved_bytes: 0,
        now_unix: 10,
    };
    assert!(validate_prepare_attachment(&open_request(), owner_actor(), input.clone()).is_err());
    input.size_bytes = 1;
    input.repository_reserved_bytes =
        RequestAttachmentLimits::default().max_repository_storage_bytes;
    assert!(validate_prepare_attachment(&open_request(), owner_actor(), input).is_err());
}

#[test]
fn finish_requires_exact_receipts_and_remains_idempotent_after_processing_starts() {
    let upload = uploaded();
    let processing =
        transition_attachment(&upload, RequestAttachmentState::Processing, None, 12).unwrap();
    let repeated = finish_attachment_upload(
        &processing,
        "user_1",
        "upload_1",
        &[RequestAttachmentPartReceipt {
            part_number: 1,
            size_bytes: 10,
            sha256: "b".repeat(64),
        }],
        processing.original.clone().unwrap(),
        13,
    )
    .unwrap();
    assert_eq!(repeated, processing);
}

#[test]
fn source_validation_enforces_identity_detected_kind_pixel_and_duration_limits() {
    let upload = uploaded();
    let video = |duration_millis| {
        Some(RequestAttachmentVideoMetadata {
            width: 1920,
            height: 1080,
            duration_millis,
        })
    };
    let photo = Some(RequestAttachmentImageMetadata {
        width: 100,
        height: 80,
    });
    assert!(
        mark_processing_source_validated(&upload, source("video/mp4", None, video(1)), 20).is_err()
    );
    assert!(
        mark_processing_source_validated(
            &upload,
            source(
                "image/png",
                Some(RequestAttachmentImageMetadata {
                    width: 10_000,
                    height: 10_000,
                }),
                None,
            ),
            20,
        )
        .is_err()
    );
    let mut mismatched = source("image/png", photo, None);
    mismatched.size_bytes = 11;
    assert_eq!(
        mark_processing_source_validated(&upload, mismatched, 20).unwrap_err(),
        DomainError::conflict("validated source does not match prepared attachment")
    );
    let mut video_upload = upload;
    video_upload.kind = RequestAttachmentKind::Video;
    video_upload.declared_media_type = "video/mp4".into();
    assert!(
        mark_processing_source_validated(
            &video_upload,
            source("video/mp4", None, video(600_001)),
            20
        )
        .is_err()
    );
}
