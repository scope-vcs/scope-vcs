use super::{RequestTarget, decode_json_response, routes};
use crate::api::ApiSession;
use anyhow::{Context, bail};
use reqwest::{Url, blocking::Client};
use scope_api_contract::attachments::{
    FinishRequestAttachmentRequest, PrepareRequestAttachmentRequest,
    PrepareRequestAttachmentResponse, RequestAttachmentLimitsResponse,
    RequestAttachmentPartReceiptResponse, RequestAttachmentResponse,
};
use std::time::Duration;

const PART_TIMEOUT: Duration = Duration::from_secs(120);
const SLOWEST_COMPLETING_PART_BYTES_PER_SEC: u64 = 16 * 1024;

pub(crate) fn get_request_attachment_limits(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
) -> anyhow::Result<RequestAttachmentLimitsResponse> {
    api.get(target.route(routes::repo_request_attachment_limits))
        .execute(target.ctx("load request attachment limits"))
}

pub(crate) fn prepare_request_attachment(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    request: &PrepareRequestAttachmentRequest,
) -> anyhow::Result<PrepareRequestAttachmentResponse> {
    api.post(target.route(routes::repo_request_attachment_prepare))
        .json(request)
        .execute(target.ctx("prepare request attachment"))
}

pub(crate) fn finish_request_attachment(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    attachment_id: &str,
    request: &FinishRequestAttachmentRequest,
) -> anyhow::Result<RequestAttachmentResponse> {
    api.post(routes::repo_request_attachment_finish(
        target.owner,
        target.repo,
        target.request_id,
        attachment_id,
    ))
    .json(request)
    .execute(target.ctx("finish request attachment"))
}

pub(crate) fn get_request_attachment(
    api: ApiSession<'_>,
    target: RequestTarget<'_>,
    attachment_id: &str,
) -> anyhow::Result<RequestAttachmentResponse> {
    api.get(routes::repo_request_attachment(
        target.owner,
        target.repo,
        target.request_id,
        attachment_id,
    ))
    .execute(target.ctx("load request attachment"))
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
        .timeout(part_timeout(bytes.len() as u64))
        .body(bytes)
        .send()
        .context("upload request attachment part")?;
    decode_json_response(response, "upload request attachment part")
}

fn part_timeout(part_bytes: u64) -> Duration {
    PART_TIMEOUT + Duration::from_secs(part_bytes.div_ceil(SLOWEST_COMPLETING_PART_BYTES_PER_SEC))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_part_has_time_to_arrive_on_a_slow_link() {
        let full_part = 8 * 1024 * 1024;
        assert!(part_timeout(full_part) > Duration::from_secs(full_part / 20_000));
        assert!(part_timeout(200 * 1024) < Duration::from_secs(150));
    }
}
