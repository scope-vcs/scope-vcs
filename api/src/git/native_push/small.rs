use super::{MAX_PUSH_HAVES, PushCommands, replay};
use crate::{error::ApiError, git::GitTransferClock, vcs::git_bridge::SentPush};
use axum::body::Bytes;

const MAX_DIRECT_PUSH_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::git) struct ClientReport {
    pub(in crate::git) report_status: bool,
    pub(in crate::git) side_band_bytes: Option<usize>,
    pub(super) unusual: bool,
}

pub(super) fn rewrite_capabilities(capabilities: &str) -> (String, ClientReport) {
    let mut client = ClientReport::default();
    let mut kept = vec!["report-status".to_string()];
    for capability in capabilities.split(' ').filter(|value| !value.is_empty()) {
        match capability {
            "report-status" | "report-status-v2" => client.report_status = true,
            "side-band-64k" => client.side_band_bytes = Some(65_515),
            "side-band" => {
                client.side_band_bytes = client.side_band_bytes.or(Some(995));
            }
            other => {
                let named = ["agent=", "session-id="];
                client.unusual |= !matches!(other, "quiet" | "atomic" | "object-format=sha1")
                    && !named.iter().any(|name| other.starts_with(name));
                kept.push(other.to_string());
            }
        }
    }
    (kept.join(" "), client)
}

impl PushCommands {
    pub(in crate::git) async fn small_push(
        &mut self,
        length: Option<u64>,
        clock: GitTransferClock,
    ) -> Result<Option<(String, SentPush)>, ApiError> {
        let length = length.and_then(|length| usize::try_from(length).ok());
        let every_have = self.haves.len() < MAX_PUSH_HAVES;
        let plain = self.client.report_status && !self.client.unusual && every_have;
        let (Some(length @ ..=MAX_DIRECT_PUSH_BYTES), [update], true) =
            (length, self.updates.as_slice(), plain)
        else {
            return Ok(None);
        };
        let Some(new) = update.new.clone() else {
            return Ok(None);
        };
        let mut chunks = std::mem::take(&mut self.body).into_data_stream();
        let mut read = Vec::with_capacity(length);
        while read.len() <= length
            && let Some(chunk) = clock.next_upload_chunk(&mut chunks).await?
        {
            read.extend_from_slice(&chunk.map_err(ApiError::bad_request)?);
        }
        let read = Bytes::from(read);
        self.body = replay(read.clone(), chunks);
        let commands = usize::try_from(self.rewritten).map_err(ApiError::internal)?;
        if read.len() != length || !read[commands..].starts_with(b"PACK") {
            return Ok(None);
        }
        let sent = SentPush {
            old: update.old.clone(),
            new,
            haves: self.haves.clone(),
            pack: read.slice(commands..),
        };
        Ok(Some((update.refname.clone(), sent)))
    }
}
