use super::{RequestTarget, decode_json_response, routes};
use anyhow::{Context, bail};
use reqwest::{Method, Url, blocking::Client};
use scope_api_contract::attachments::{
    FinishRequestAttachmentRequest, PrepareRequestAttachmentRequest,
    PrepareRequestAttachmentResponse, RequestAttachmentLimitsResponse,
    RequestAttachmentPartReceiptResponse, RequestAttachmentResponse,
};
use std::time::Duration;

impl RequestTarget<'_> {
    pub(crate) fn attachment_limits(self) -> anyhow::Result<RequestAttachmentLimitsResponse> {
        self.execute(
            self.route(Method::GET, routes::repo_request_attachment_limits),
            "load request attachment limits",
        )
    }

    pub(crate) fn prepare_attachment(
        self,
        request: &PrepareRequestAttachmentRequest,
    ) -> anyhow::Result<PrepareRequestAttachmentResponse> {
        self.execute(
            self.route(Method::POST, routes::repo_request_attachment_prepare)
                .json(request),
            "prepare request attachment",
        )
    }

    pub(crate) fn finish_attachment(
        self,
        attachment_id: &str,
        request: &FinishRequestAttachmentRequest,
    ) -> anyhow::Result<RequestAttachmentResponse> {
        let path = routes::repo_request_attachment_finish(
            self.owner,
            self.repo,
            self.request_id,
            attachment_id,
        );
        self.execute(
            self.api.request(Method::POST, path).json(request),
            "finish request attachment",
        )
    }

    pub(crate) fn attachment(
        self,
        attachment_id: &str,
    ) -> anyhow::Result<RequestAttachmentResponse> {
        let path =
            routes::repo_request_attachment(self.owner, self.repo, self.request_id, attachment_id);
        self.execute(
            self.api.request(Method::GET, path),
            "load request attachment",
        )
    }
}

pub(crate) fn upload_request_attachment_part(
    client: &Client,
    media_base_url: &str,
    grant: &str,
    upload_id: &str,
    part_number: u32,
    bytes: Vec<u8>,
) -> anyhow::Result<RequestAttachmentPartReceiptResponse> {
    let url = upload_part_url(media_base_url, upload_id, part_number)?;
    let response = client
        .put(url)
        .bearer_auth(grant)
        .timeout(Duration::from_secs(120))
        .body(bytes)
        .send()
        .context("upload request attachment part")?;
    decode_json_response(response, "upload request attachment part")
}

fn upload_part_url(media_base_url: &str, upload_id: &str, part_number: u32) -> anyhow::Result<Url> {
    let mut url = Url::parse(media_base_url).context("parse attachment media service URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("attachment media service returned an invalid upload URL");
    }
    let part_number = part_number.to_string();
    let mut segments = url
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!("attachment media service returned an invalid upload URL"))?;
    segments.pop_if_empty();
    segments.extend(["v1", "uploads", upload_id, "parts", &part_number]);
    drop(segments);
    Ok(url)
}
