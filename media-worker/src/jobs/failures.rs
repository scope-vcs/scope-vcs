use crate::codec::{CodecFailure, CodecFailureKind};
use scope_domain::requests::attachments::{RequestAttachmentFailure, RequestAttachmentFailureCode};
use scope_media_storage::{MediaStorageError, MediaStorageErrorKind};

pub(super) const DECLARED_TYPE_MISMATCH: &str =
    "The uploaded media does not match its declared type. Upload it with the correct file type.";

const PROCESSING_FAILED: &str = "Media processing failed. Retry processing.";

pub(super) fn retryable_internal_failure() -> RequestAttachmentFailure {
    RequestAttachmentFailure {
        code: RequestAttachmentFailureCode::Internal,
        message: PROCESSING_FAILED.to_owned(),
        retryable: true,
    }
}

pub(super) fn codec_failure(error: &CodecFailure) -> RequestAttachmentFailure {
    let code = match error.kind {
        CodecFailureKind::InvalidMedia => RequestAttachmentFailureCode::InvalidMedia,
        CodecFailureKind::UnsupportedMedia => RequestAttachmentFailureCode::UnsupportedMedia,
        CodecFailureKind::MediaLimitExceeded => RequestAttachmentFailureCode::MediaLimitExceeded,
        CodecFailureKind::CorruptMedia | CodecFailureKind::DeclaredKindMismatch => {
            RequestAttachmentFailureCode::CorruptMedia
        }
        CodecFailureKind::TimedOut | CodecFailureKind::CodecFailed => {
            RequestAttachmentFailureCode::CodecFailed
        }
        CodecFailureKind::Internal => RequestAttachmentFailureCode::Internal,
    };
    RequestAttachmentFailure {
        code,
        message: codec_user_message(error.kind).to_owned(),
        retryable: error.retryable(),
    }
}

pub(super) fn storage_failure(error: &MediaStorageError) -> RequestAttachmentFailure {
    let (code, retryable, message) = match error.kind {
        MediaStorageErrorKind::Integrity | MediaStorageErrorKind::NotFound => (
            RequestAttachmentFailureCode::CorruptMedia,
            false,
            "The uploaded file could not be read. Upload it again.",
        ),
        MediaStorageErrorKind::InvalidInput => (
            RequestAttachmentFailureCode::Internal,
            false,
            PROCESSING_FAILED,
        ),
        MediaStorageErrorKind::CapacityExhausted
        | MediaStorageErrorKind::Internal
        | MediaStorageErrorKind::ServiceUnavailable => (
            RequestAttachmentFailureCode::StorageUnavailable,
            true,
            "Media storage is temporarily unavailable. Retry processing.",
        ),
    };
    RequestAttachmentFailure {
        code,
        message: message.to_owned(),
        retryable,
    }
}

fn codec_user_message(kind: CodecFailureKind) -> &'static str {
    match kind {
        CodecFailureKind::InvalidMedia => "The uploaded file is not valid media.",
        CodecFailureKind::CorruptMedia => {
            "The uploaded file is corrupt or could not be fully decoded."
        }
        CodecFailureKind::UnsupportedMedia => "This media format or codec is not supported.",
        CodecFailureKind::MediaLimitExceeded => "The uploaded file exceeds the media limits.",
        CodecFailureKind::DeclaredKindMismatch => DECLARED_TYPE_MISMATCH,
        CodecFailureKind::TimedOut => {
            "Media conversion took too long. Upload a shorter or smaller file."
        }
        CodecFailureKind::CodecFailed => "Media conversion failed. Retry processing.",
        CodecFailureKind::Internal => PROCESSING_FAILED,
    }
}
