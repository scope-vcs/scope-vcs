use scope_domain::requests::attachments::{
    self as domain, RequestAttachmentDerivativeKind as DomainRequestAttachmentDerivativeKind,
    RequestAttachmentFailureCode as DomainRequestAttachmentFailureCode,
    RequestAttachmentKind as DomainRequestAttachmentKind,
    RequestAttachmentState as DomainRequestAttachmentState,
};

contract_types! {
    #[derive(Copy, Eq, PartialEq)]
    pub enum RequestAttachmentTargetKind {
        Description,
        Discussion,
        Reply,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentTargetInput {
        pub kind: RequestAttachmentTargetKind,
        pub discussion_id: Option<String>,
    }
}

impl TryFrom<RequestAttachmentTargetInput> for domain::RequestAttachmentTarget {
    type Error = scope_domain::error::DomainError;

    fn try_from(value: RequestAttachmentTargetInput) -> Result<Self, Self::Error> {
        use domain::RequestAttachmentTarget;
        let discussion_id = value
            .discussion_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        match value.kind {
            RequestAttachmentTargetKind::Description if discussion_id.is_none() => {
                Ok(RequestAttachmentTarget::Description)
            }
            RequestAttachmentTargetKind::Description => {
                Err(scope_domain::error::DomainError::invalid_input(
                    "description attachment target cannot include a discussion id",
                ))
            }
            RequestAttachmentTargetKind::Discussion => {
                Ok(RequestAttachmentTarget::Discussion { discussion_id })
            }
            RequestAttachmentTargetKind::Reply => discussion_id
                .map(|discussion_id| RequestAttachmentTarget::Reply { discussion_id })
                .ok_or_else(|| {
                    scope_domain::error::DomainError::invalid_input(
                        "reply attachment target requires a discussion id",
                    )
                }),
        }
    }
}

wire_enum!(RequestAttachmentKind => DomainRequestAttachmentKind { Photo, Video });

wire_enum!(RequestAttachmentState => DomainRequestAttachmentState {
    Prepared,
    Uploaded,
    Processing,
    Ready,
    Failed,
    Rejected,
});

wire_enum!(RequestAttachmentDerivativeKind => DomainRequestAttachmentDerivativeKind {
    ImagePreview,
    VideoPlayback,
    VideoPoster,
});

wire_enum!(RequestAttachmentFailureCode => DomainRequestAttachmentFailureCode {
    InvalidMedia,
    CorruptMedia,
    UnsupportedMedia,
    MediaLimitExceeded,
    CodecFailed,
    StorageUnavailable,
    Internal,
});

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentLimitsResponse {
        pub accepted_photo_media_types: Vec<String>,
        pub accepted_video_media_types: Vec<String>,
        pub max_photo_bytes: u64,
        pub max_video_bytes: u64,
        pub max_video_duration_seconds: u64,
        pub max_attachments_per_content: usize,
        pub max_request_source_bytes: u64,
        pub max_repository_storage_bytes: u64,
        pub max_photo_pixels: u64,
        pub preferred_part_bytes: u64,
        pub max_concurrent_parts: usize,
        pub incomplete_upload_ttl_seconds: u64,
        pub unbound_attachment_ttl_seconds: u64,
    }
}

impl From<domain::RequestAttachmentLimits> for RequestAttachmentLimitsResponse {
    fn from(value: domain::RequestAttachmentLimits) -> Self {
        Self {
            accepted_photo_media_types: domain::REQUEST_ATTACHMENT_PHOTO_MEDIA_TYPES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            accepted_video_media_types: domain::REQUEST_ATTACHMENT_VIDEO_MEDIA_TYPES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            max_photo_bytes: value.max_photo_bytes,
            max_video_bytes: value.max_video_bytes,
            max_video_duration_seconds: value.max_video_duration_seconds,
            max_attachments_per_content: value.max_attachments_per_content,
            max_request_source_bytes: value.max_request_source_bytes,
            max_repository_storage_bytes: value.max_repository_storage_bytes,
            max_photo_pixels: value.max_photo_pixels,
            preferred_part_bytes: value.preferred_part_bytes,
            max_concurrent_parts: value.max_concurrent_parts,
            incomplete_upload_ttl_seconds: value.incomplete_upload_ttl_seconds,
            unbound_attachment_ttl_seconds: value.unbound_attachment_ttl_seconds,
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct PrepareRequestAttachmentRequest {
        pub operation_id: String,
        pub target: RequestAttachmentTargetInput,
        pub filename: String,
        pub declared_media_type: String,
        pub size_bytes: u64,
        pub sha256: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct PrepareRequestAttachmentResponse {
        pub attachment: RequestAttachmentResponse,
        pub transfer: RequestAttachmentTransferResponse,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentTransferResponse {
        pub upload_id: String,
        pub media_base_url: String,
        pub grant: String,
        pub expires_at_unix: u64,
        pub preferred_part_bytes: u64,
        pub max_concurrent_parts: usize,
        pub acknowledged_parts: Vec<RequestAttachmentPartReceiptResponse>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentPartReceiptResponse:
        From<domain::RequestAttachmentPartReceipt> + Into<domain::RequestAttachmentPartReceipt>
    {
        pub part_number: u32,
        pub size_bytes: u64,
        pub sha256: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct FinishRequestAttachmentRequest {
        pub upload_id: String,
        pub parts: Vec<RequestAttachmentPartReceiptResponse>,
    }

    #[derive(Eq, PartialEq)]
    pub struct RetryRequestAttachmentRequest {
        pub operation_id: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentListResponse {
        pub attachments: Vec<RequestAttachmentResponse>,
        pub media_cache_key: String,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentResponse {
        pub id: String,
        pub request_id: String,
        pub uploader_user_id: String,
        pub filename: String,
        pub declared_media_type: String,
        pub detected_media_type: Option<String>,
        pub kind: RequestAttachmentKind,
        pub size_bytes: u64,
        pub sha256: String,
        pub state: RequestAttachmentState,
        pub original_download_available: bool,
        pub failure: Option<RequestAttachmentFailureResponse>,
        pub image: Option<RequestAttachmentImageMetadataResponse>,
        pub video: Option<RequestAttachmentVideoMetadataResponse>,
        pub derivatives: Vec<RequestAttachmentDerivativeResponse>,
        pub created_at_unix: u64,
        pub updated_at_unix: u64,
    }
}

impl From<domain::RequestAttachment> for RequestAttachmentResponse {
    fn from(value: domain::RequestAttachment) -> Self {
        Self::from(&value)
    }
}

impl From<&domain::RequestAttachment> for RequestAttachmentResponse {
    fn from(value: &domain::RequestAttachment) -> Self {
        Self {
            id: value.id.clone(),
            request_id: value.request_id.clone(),
            uploader_user_id: value.uploader_user_id.clone(),
            filename: value.filename.clone(),
            declared_media_type: value.declared_media_type.clone(),
            detected_media_type: value.detected_media_type.clone(),
            kind: value.kind.into(),
            size_bytes: value.size_bytes,
            sha256: value.sha256.clone(),
            state: value.state.into(),
            original_download_available: value.original_is_grantable(),
            failure: value.failure.as_ref().map(Into::into),
            image: value.image.as_ref().map(Into::into),
            video: value.video.as_ref().map(Into::into),
            derivatives: value.derivatives.iter().map(Into::into).collect(),
            created_at_unix: value.created_at_unix,
            updated_at_unix: value.updated_at_unix,
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentImageMetadataResponse:
        From<&domain::RequestAttachmentImageMetadata>
    {
        pub width: u32,
        pub height: u32,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentVideoMetadataResponse:
        From<&domain::RequestAttachmentVideoMetadata>
    {
        pub width: u32,
        pub height: u32,
        pub duration_millis: u64,
    }

    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentDerivativeResponse {
        pub id: String,
        pub kind: RequestAttachmentDerivativeKind,
        pub media_type: String,
        pub size_bytes: u64,
        pub width: Option<u32>,
        pub height: Option<u32>,
        pub duration_millis: Option<u64>,
    }
}

impl From<&domain::RequestAttachmentDerivative> for RequestAttachmentDerivativeResponse {
    fn from(value: &domain::RequestAttachmentDerivative) -> Self {
        Self {
            id: value.id.clone(),
            kind: value.kind.into(),
            media_type: value.media_type.clone(),
            size_bytes: value.object.size_bytes,
            width: value.width,
            height: value.height,
            duration_millis: value.duration_millis,
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentFailureResponse {
        pub code: RequestAttachmentFailureCode,
        pub message: String,
        pub retryable: bool,
    }
}

impl From<&domain::RequestAttachmentFailure> for RequestAttachmentFailureResponse {
    fn from(value: &domain::RequestAttachmentFailure) -> Self {
        Self {
            code: value.code.into(),
            message: value.message.clone(),
            retryable: value.retryable,
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RequestAttachmentUploadGrantClaims {
        pub attachment_id: String,
        pub repository_id: String,
        pub request_id: String,
        pub uploader_user_id: String,
        pub upload_id: String,
        pub expires_at_unix: u64,
    }
}

impl RequestAttachmentUploadGrantClaims {
    pub fn allows_part(&self, upload_id: &str, attachment_id: &str, now_unix: u64) -> bool {
        now_unix < self.expires_at_unix
            && self.upload_id == upload_id
            && self.attachment_id == attachment_id
    }
}
