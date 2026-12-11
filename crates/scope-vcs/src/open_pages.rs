use crate::{
    error::VcsError,
    manifest::ZoneManifest,
    manifest_chunks::{chunked_manifest_root, concat_chunks, manifest_id},
    wire::OpenResponse,
};
use scope_domain::views::ZoneId;
use std::collections::BTreeMap;

pub const DEFAULT_OPEN_PAGE_ENTRIES: u32 = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPage {
    More(String),
    Complete,
    Moved,
}

#[derive(Debug, Default)]
pub struct OpenPages {
    first: Option<OpenResponse>,
    chunks: BTreeMap<ZoneId, Vec<Vec<u8>>>,
}

impl OpenPages {
    pub fn push(&mut self, mut page: OpenResponse) -> Result<OpenPage, VcsError> {
        let chunks = std::mem::take(&mut page.manifest_chunks);
        let cursor = page.next_manifest_cursor.take();
        match &self.first {
            None => self.first = Some(page),
            Some(first)
                if first.zones != page.zones
                    || first.repo_id != page.repo_id
                    || first.view != page.view
                    || first.incarnation_id != page.incarnation_id
                    || first.policy_digest != page.policy_digest
                    || first.change_id != page.change_id =>
            {
                return Ok(OpenPage::Moved);
            }
            Some(_) => {}
        }
        for chunk in chunks {
            let received = self.chunks.entry(chunk.zone).or_default();
            if usize::try_from(chunk.index).ok() != Some(received.len()) {
                return Err(VcsError::Malformed("manifest chunk sequence"));
            }
            received.push(chunk.bytes);
        }
        Ok(cursor.map_or(OpenPage::Complete, OpenPage::More))
    }

    pub fn finish(self) -> Result<OpenResponse, VcsError> {
        let mut response = self.first.ok_or(VcsError::Malformed("open response"))?;
        let mut chunks = self.chunks;
        for summary in &mut response.zones {
            let inline = response.inline_manifests.contains_key(&summary.zone);
            let Some(received) = chunks.remove(&summary.zone) else {
                if summary.manifest_id.is_some() && !inline {
                    return Err(VcsError::Malformed("missing zone manifest"));
                }
                continue;
            };
            let Some(root) = summary.manifest_id else {
                return Err(VcsError::Malformed("manifest chunks for an empty zone"));
            };
            if inline {
                return Err(VcsError::Malformed(
                    "zone manifest sent both inline and paged",
                ));
            }
            let ids = received
                .iter()
                .map(|bytes| manifest_id(bytes))
                .collect::<Vec<_>>();
            if chunked_manifest_root(&ids) != root {
                return Err(VcsError::Integrity("zone manifest chunks"));
            }
            let manifest = concat_chunks(
                received
                    .iter()
                    .map(|bytes| ZoneManifest::decode_canonical(bytes))
                    .collect::<Result<_, _>>()?,
            )?;
            let bytes = manifest.encode_canonical();
            summary.manifest_id = Some(manifest_id(&bytes));
            response
                .inline_manifests
                .insert(summary.zone.clone(), bytes);
        }
        if !chunks.is_empty() {
            return Err(VcsError::Malformed("manifest chunks for an unknown zone"));
        }
        Ok(response)
    }
}
