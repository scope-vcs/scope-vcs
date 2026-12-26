use super::{
    UploadPackPacket,
    direct::{PlainFetch, RefListing},
    upload_pack_oid, upload_pack_packets,
};
use crate::{
    error::ApiError,
    git::fetch_timing,
    vcs::git_bridge::{GitRead, HistoryReach, MainNegotiation, RECENT_COMMITS, RequestRefs},
};
use axum::http::HeaderMap;
use std::{collections::BTreeSet, process::Command};

const GIT_PROTOCOL_HEADER: &str = "git-protocol";
const LS_REFS_COMMAND: &[u8] = b"command=ls-refs";
const FETCH_COMMAND: &[u8] = b"command=fetch";
const REF_PREFIX: &[u8] = b"ref-prefix ";
pub(super) const DEEPEN: &[u8] = b"deepen";
const MAX_ANCHOR_HINTS: usize = 1024;
pub(super) const MAX_NEGOTIATION_HAVES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitProtocol {
    V0,
    V2,
}

impl GitProtocol {
    pub(crate) fn of(headers: &HeaderMap) -> Self {
        let v2 = headers
            .get_all(GIT_PROTOCOL_HEADER)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(':'))
            .any(|parameter| parameter.trim() == "version=2");
        if v2 { Self::V2 } else { Self::V0 }
    }

    pub(crate) fn configure(self, command: &mut Command) {
        if self == Self::V2 {
            command.env("GIT_PROTOCOL", "version=2");
        }
    }

    pub(crate) fn upload_pack_request(self, request: &[u8]) -> Result<GitRead, ApiError> {
        let packets = upload_pack_packets(request)?;
        let command = packets
            .first()
            .map(|packet| packet.payload.trim_ascii_end());
        match (self, command) {
            (Self::V0, _) | (Self::V2, Some(FETCH_COMMAND)) => self.fetch(&packets),
            (Self::V2, Some(LS_REFS_COMMAND)) => {
                fetch_timing::reason("ls_refs");
                let shown = ref_listing(&packets);
                let named_refs = packets
                    .iter()
                    .filter_map(|packet| packet.payload.strip_prefix(REF_PREFIX))
                    .map(|prefix| {
                        std::str::from_utf8(prefix.trim_ascii_end())
                            .map(str::to_string)
                            .map_err(|_| ApiError::bad_request("malformed Git ref prefix"))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(GitRead::List(RequestRefs::listed(named_refs), shown))
            }
            (Self::V2, _) => Err(ApiError::bad_request("unsupported Git protocol v2 command")),
        }
    }

    fn fetch(self, packets: &[UploadPackPacket<'_>]) -> Result<GitRead, ApiError> {
        let mut fallback = (self == Self::V0).then_some("v0");
        let mut wants = BTreeSet::new();
        let mut by_ref = false;
        let mut depth = None;
        let mut haves = BTreeSet::new();
        let mut anchor_hints = Vec::new();
        let mut fetched = Vec::new();
        for packet in packets {
            let line = packet.payload;
            if let Some(raw) = line.strip_prefix(b"want ") {
                wants.insert(upload_pack_oid(raw)?);
                if wants.len() > 1 {
                    fallback.get_or_insert("multiple_wants");
                }
                continue;
            }
            if line.starts_with(b"done") {
                fallback.get_or_insert("done");
            } else if line.starts_with(b"want-ref ") {
                by_ref = true;
                fallback.get_or_insert("want_ref");
            } else if let Some(limit) = line.strip_prefix(DEEPEN) {
                depth = depth.max(Some(requested_depth(limit)));
                fallback.get_or_insert("shallow");
            } else if line.starts_with(b"shallow ") {
                fallback.get_or_insert("shallow");
            }
            let Some(raw) = line
                .strip_prefix(b"have ")
                .or_else(|| line.strip_prefix(b"shallow "))
            else {
                continue;
            };
            let oid = upload_pack_oid(raw)?;
            if line.starts_with(b"have ") && fetched.len() < MAX_ANCHOR_HINTS {
                fetched.push(oid.clone());
            }
            if haves.len() == MAX_NEGOTIATION_HAVES {
                fallback.get_or_insert("have_limit");
                continue;
            }
            if haves.insert(oid.clone()) && anchor_hints.len() < MAX_ANCHOR_HINTS {
                anchor_hints.push(oid);
            }
        }
        fetch_timing::reason(fallback.unwrap_or(if haves.is_empty() {
            "no_haves"
        } else if wants.is_empty() {
            "no_want"
        } else {
            "negotiate_main"
        }));
        let reach = match (depth, self) {
            (Some(depth), _) if depth > RECENT_COMMITS => HistoryReach::Full,
            (None, Self::V2) if haves.is_empty() => HistoryReach::Full,
            (None, Self::V0) if haves.is_empty() => HistoryReach::RecentFirst,
            _ => HistoryReach::Recent,
        };
        let done = fallback == Some("done");
        let quiet = packets
            .iter()
            .any(|packet| packet.payload.trim_ascii_end() == b"no-progress");
        let round = wants
            .first()
            .filter(|_| (done || fallback.is_none()) && !haves.is_empty())
            .map(|want| MainNegotiation {
                want: want.clone(),
                haves,
            });
        let want_lines = packets
            .iter()
            .filter(|packet| packet.payload.starts_with(b"want "));
        let one_want = want_lines.count() == 1;
        let plain = round
            .clone()
            .filter(|_| one_want && packets.iter().all(is_plain))
            .map(|round| PlainFetch { round, done, quiet });
        let negotiation = round.filter(|_| !done);
        if by_ref {
            wants.clear();
        }
        if depth.is_some() {
            fetched.clear();
        }
        Ok(GitRead::Fetch {
            wants,
            anchor_hints,
            fetched,
            negotiation,
            plain,
            reach,
        })
    }
}

fn is_plain(packet: &UploadPackPacket<'_>) -> bool {
    let line = packet.payload.trim_ascii_end();
    let known: [&[u8]; 6] = [
        FETCH_COMMAND,
        b"object-format=sha1",
        b"thin-pack",
        b"no-progress",
        b"include-tag",
        b"ofs-delta",
    ];
    let prefixes: [&[u8]; 4] = [b"agent=", b"session-id=", b"want ", b"have "];
    line == b"done"
        || known.contains(&line)
        || prefixes.iter().any(|prefix| line.starts_with(prefix))
}

fn ref_listing(packets: &[UploadPackPacket<'_>]) -> Option<RefListing> {
    let mut shown = RefListing::default();
    for packet in packets {
        let line = packet.payload.trim_ascii_end();
        if let Some(prefix) = line.strip_prefix(REF_PREFIX) {
            shown
                .prefixes
                .push(std::str::from_utf8(prefix).ok()?.to_string());
        } else if line == b"symrefs" {
            shown.symrefs = true;
        } else if !is_plain_listing(line) {
            return None;
        }
    }
    Some(shown)
}

fn is_plain_listing(line: &[u8]) -> bool {
    [LS_REFS_COMMAND, b"object-format=sha1", b"peel", b"unborn"].contains(&line)
        || line.starts_with(b"agent=")
        || line.starts_with(b"session-id=")
}

fn requested_depth(limit: &[u8]) -> usize {
    std::str::from_utf8(limit)
        .ok()
        .and_then(|limit| limit.trim().parse().ok())
        .unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::upload::pkt_line;

    fn request(lines: &[&str]) -> Vec<u8> {
        let mut body = Vec::new();
        for line in lines {
            match *line {
                "0001" | "0000" => body.extend_from_slice(line.as_bytes()),
                line => body.extend(pkt_line(format!("{line}\n").as_bytes())),
            }
        }
        body
    }

    #[test]
    fn version_2_lists_named_refs_transfers_fetches_and_refuses_other_commands() {
        let ls_refs = request(&[
            "command=ls-refs",
            "agent=git/2.55.0",
            "0001",
            "peel",
            "ref-prefix refs/heads/",
            "ref-prefix refs/heads/fix-parser",
            "0000",
        ]);
        let want = "a".repeat(40);
        let have = "b".repeat(40);
        let boundary = "d".repeat(40);
        let fetch = request(&[
            "command=fetch",
            "0001",
            &format!("want {want}"),
            &format!("shallow {boundary}"),
            &format!("have {have}"),
            "done",
            "0000",
        ]);
        let mut headers = HeaderMap::new();
        headers.insert(GIT_PROTOCOL_HEADER, "version=2".parse().unwrap());
        let v2 = GitProtocol::of(&headers);
        assert_eq!(v2, GitProtocol::V2);
        assert_eq!(
            v2.upload_pack_request(&ls_refs).unwrap(),
            GitRead::List(
                RequestRefs::Skip,
                Some(RefListing {
                    prefixes: vec!["refs/heads/".into(), "refs/heads/fix-parser".into()],
                    symrefs: false,
                })
            )
        );
        assert_eq!(
            v2.upload_pack_request(&fetch).unwrap(),
            GitRead::Fetch {
                wants: BTreeSet::from([want.clone()]),
                anchor_hints: vec![boundary.clone(), have.clone()],
                fetched: vec![have.clone()],
                negotiation: None,
                plain: None,
                reach: HistoryReach::Recent,
            }
        );
        let multiple_wants = request(&[
            "command=fetch",
            "0001",
            &format!("want {want}"),
            &format!("want {}", "c".repeat(40)),
            &format!("have {have}"),
            "0000",
        ]);
        assert!(matches!(
            v2.upload_pack_request(&multiple_wants).unwrap(),
            GitRead::Fetch {
                negotiation: None,
                ..
            }
        ));
        let round = [format!("want {want}"), format!("have {have}")];
        let with = |extra: &str| {
            let read = request(&["command=fetch", "0001", &round[0], &round[1], extra, "0000"]);
            match v2.upload_pack_request(&read).unwrap() {
                GitRead::Fetch { plain, .. } => plain.is_some(),
                GitRead::List(..) => false,
            }
        };
        assert!(with("ofs-delta") && with("done"));
        for unusual in [
            "filter blob:none",
            "deepen 1",
            "deepen-since 1",
            "deepen-not refs/heads/main",
            &format!("shallow {boundary}"),
            &format!("want {boundary}"),
            "want-ref refs/heads/main",
            "sideband-all",
            "packfile-uris https",
            "wait-for-done",
        ] {
            assert!(!with(unusual), "{unusual}");
        }
        let after_done = format!("want {boundary}");
        let two_wants = [
            "command=fetch",
            "0001",
            &round[0],
            &round[1],
            "done",
            &after_done,
        ];
        let read = v2.upload_pack_request(&request(&two_wants)).unwrap();
        assert!(matches!(read, GitRead::Fetch { plain: None, .. }));
        let object_info = request(&[
            "command=object-info",
            "0001",
            "size",
            &format!("oid {want}"),
            "0000",
        ]);
        assert!(v2.upload_pack_request(&object_info).is_err());
        assert_eq!(
            GitProtocol::of(&HeaderMap::new())
                .upload_pack_request(&ls_refs)
                .unwrap(),
            GitRead::Fetch {
                wants: BTreeSet::new(),
                anchor_hints: Vec::new(),
                fetched: Vec::new(),
                negotiation: None,
                plain: None,
                reach: HistoryReach::RecentFirst,
            }
        );
    }
}
