use super::pkt_line;
use crate::vcs::git_bridge::{DirectPack, MAIN_GIT_REF, MainNegotiation};
use std::collections::BTreeMap;

const FLUSH: &[u8] = b"0000";
const DELIMITER: &[u8] = b"0001";
const PACK_DATA: u8 = 1;
const PROGRESS: u8 = 2;
const MAX_BAND_BYTES: usize = 65515;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefListing {
    pub(super) prefixes: Vec<String>,
    pub(super) symrefs: bool,
}

impl RefListing {
    pub(crate) fn body(&self, refs: &BTreeMap<String, String>) -> Vec<u8> {
        let shown = |git_ref: &str| {
            let mut prefixes = self.prefixes.iter();
            self.prefixes.is_empty() || prefixes.any(|prefix| git_ref.starts_with(prefix))
        };
        let mut body = Vec::new();
        if let Some(main) = refs.get(MAIN_GIT_REF)
            && shown("HEAD")
        {
            let target = match self.symrefs {
                true => format!(" symref-target:{MAIN_GIT_REF}"),
                false => String::new(),
            };
            body.extend(pkt_line(format!("{main} HEAD{target}\n").as_bytes()));
        }
        for (git_ref, oid) in refs.iter().filter(|(git_ref, _)| shown(git_ref)) {
            body.extend(pkt_line(format!("{oid} {git_ref}\n").as_bytes()));
        }
        body.extend_from_slice(FLUSH);
        body
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlainFetch {
    pub(crate) round: MainNegotiation,
    pub(super) done: bool,
    pub(super) quiet: bool,
}

impl PlainFetch {
    pub(crate) fn body(&self, sent: &DirectPack) -> Vec<u8> {
        let mut body = Vec::with_capacity(sent.pack.len() + 1024);
        if !self.done {
            body.extend(pkt_line(b"acknowledgments\n"));
            for oid in &sent.common {
                body.extend(pkt_line(format!("ACK {oid}\n").as_bytes()));
            }
            body.extend(pkt_line(b"ready\n"));
            body.extend_from_slice(DELIMITER);
        }
        body.extend(pkt_line(b"packfile\n"));
        if !self.quiet {
            let total = format!("Total {} (delta 0), reused 0 (delta 0)\n", sent.objects);
            body.extend(pkt_line(&[&[PROGRESS], total.as_bytes()].concat()));
        }
        for chunk in sent.pack.chunks(MAX_BAND_BYTES) {
            body.extend(pkt_line(&[&[PACK_DATA], chunk].concat()));
        }
        body.extend_from_slice(FLUSH);
        body
    }
}
