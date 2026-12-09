use super::{UploadPackPacket, pkt_line, pkt_line_length, upload_pack_oid, upload_pack_packets};
use crate::error::ApiError;
use axum::http::HeaderMap;
use scope_domain::requests::GitFetchAsk;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
};

const GIT_PROTOCOL_HEADER: &str = "git-protocol";
const LS_REFS_COMMAND: &[u8] = b"command=ls-refs";
const FETCH_COMMAND: &[u8] = b"command=fetch";
const REF_PREFIX: &[u8] = b"ref-prefix ";
const MAX_UPLOAD_PACK_HAVES: usize = 1024;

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

    pub(crate) fn upload_pack_ask(self, request: &[u8]) -> Result<GitFetchAsk, ApiError> {
        let packets = upload_pack_packets(request)?;
        self.upload_pack_ask_packets(&packets)
    }

    fn upload_pack_ask_packets(
        self,
        packets: &[UploadPackPacket<'_>],
    ) -> Result<GitFetchAsk, ApiError> {
        let command = packets
            .first()
            .map(|packet| packet.payload.trim_ascii_end());
        match (self, command) {
            (Self::V0, _) | (Self::V2, Some(FETCH_COMMAND)) => {
                return Ok(GitFetchAsk::Transfer {
                    shallow: packets
                        .iter()
                        .any(|packet| packet.payload.starts_with(b"shallow ")),
                    wants: packets
                        .iter()
                        .filter_map(|packet| packet.payload.strip_prefix(b"want "))
                        .map(|object| {
                            upload_pack_oid(object)
                                .map(|oid| String::from_utf8_lossy(&oid).into_owned())
                        })
                        .collect::<Result<_, _>>()?,
                });
            }
            (Self::V2, Some(LS_REFS_COMMAND)) => {}
            (Self::V2, _) => {
                return Err(ApiError::bad_request("unsupported Git protocol v2 command"));
            }
        }
        let named_refs = packets
            .iter()
            .filter_map(|packet| packet.payload.strip_prefix(REF_PREFIX))
            .map(|prefix| {
                std::str::from_utf8(prefix.trim_ascii_end())
                    .map(str::to_string)
                    .map_err(|_| ApiError::bad_request("malformed Git ref prefix"))
            })
            .collect::<Result<_, _>>()?;
        Ok(GitFetchAsk::Listing { named_refs })
    }

    pub(crate) fn upload_pack_haves(self, request: &[u8]) -> Result<Option<Vec<String>>, ApiError> {
        let packets = upload_pack_packets(request)?;
        if matches!(
            self.upload_pack_ask_packets(&packets)?,
            GitFetchAsk::Listing { .. }
        ) {
            return Ok(None);
        }
        let mut objects = BTreeSet::new();
        for packet in &packets {
            let Some(raw) = packet
                .payload
                .strip_prefix(b"have ")
                .or_else(|| packet.payload.strip_prefix(b"shallow "))
            else {
                continue;
            };
            let oid = upload_pack_oid(raw)?;
            if objects.len() < MAX_UPLOAD_PACK_HAVES {
                objects.insert(String::from_utf8_lossy(&oid).into_owned());
            }
        }
        Ok(Some(objects.into_iter().collect()))
    }
}

pub(crate) fn splice_ls_refs(
    listing: &[u8],
    refs: &[(String, String)],
) -> Result<Vec<u8>, ApiError> {
    let invalid = || ApiError::internal_message("unexpected Git ls-refs response");
    let mut lines = BTreeMap::new();
    let mut offset = 0;
    loop {
        let length = listing
            .get(offset..offset + 4)
            .and_then(pkt_line_length)
            .ok_or_else(invalid)?;
        if length == 0 {
            break;
        }
        let line = listing
            .get(offset..offset + length)
            .filter(|line| line.len() > 4)
            .ok_or_else(invalid)?;
        let name = line[4..]
            .split(|byte| *byte == b' ')
            .nth(1)
            .map(<[u8]>::trim_ascii_end)
            .ok_or_else(invalid)?;
        lines.insert(name.to_vec(), line.to_vec());
        offset += length;
    }
    if offset + 4 != listing.len() {
        return Err(invalid());
    }
    for (name, oid) in refs {
        lines
            .entry(name.as_bytes().to_vec())
            .or_insert_with(|| pkt_line(format!("{oid} {name}\n").as_bytes()));
    }
    let mut spliced = lines.into_values().flatten().collect::<Vec<_>>();
    spliced.extend_from_slice(b"0000");
    Ok(spliced)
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
        let fetch = request(&[
            "command=fetch",
            "0001",
            &format!("want {want}"),
            "done",
            "0000",
        ]);
        let mut headers = HeaderMap::new();
        headers.insert(GIT_PROTOCOL_HEADER, "version=2".parse().unwrap());
        let v2 = GitProtocol::of(&headers);
        assert_eq!(v2, GitProtocol::V2);
        assert_eq!(
            v2.upload_pack_ask(&ls_refs).unwrap(),
            GitFetchAsk::Listing {
                named_refs: [
                    "refs/heads/".to_string(),
                    "refs/heads/fix-parser".to_string()
                ]
                .into()
            }
        );
        assert_eq!(
            v2.upload_pack_ask(&fetch).unwrap(),
            GitFetchAsk::Transfer {
                wants: vec![want.clone()],
                shallow: false,
            }
        );
        let object_info = request(&[
            "command=object-info",
            "0001",
            "size",
            &format!("oid {want}"),
            "0000",
        ]);
        assert!(v2.upload_pack_ask(&object_info).is_err());
        assert_eq!(
            GitProtocol::of(&HeaderMap::new())
                .upload_pack_ask(&ls_refs)
                .unwrap(),
            GitFetchAsk::Transfer {
                wants: Default::default(),
                shallow: false,
            }
        );
    }

    #[test]
    fn spliced_ls_refs_keep_git_lines_and_add_missing_refs_in_name_order() {
        let listing = [
            pkt_line(b"aaaa HEAD symref-target:refs/heads/main\n"),
            pkt_line(b"aaaa refs/heads/main\n"),
            pkt_line(b"bbbb refs/heads/zeta\n"),
            b"0000".to_vec(),
        ]
        .concat();
        let refs = [
            ("refs/heads/agent".to_string(), "cccc".to_string()),
            ("refs/heads/zeta".to_string(), "dddd".to_string()),
        ];
        assert_eq!(
            splice_ls_refs(&listing, &refs).unwrap(),
            [
                pkt_line(b"aaaa HEAD symref-target:refs/heads/main\n"),
                pkt_line(b"cccc refs/heads/agent\n"),
                pkt_line(b"aaaa refs/heads/main\n"),
                pkt_line(b"bbbb refs/heads/zeta\n"),
                b"0000".to_vec(),
            ]
            .concat()
        );
        assert!(splice_ls_refs(b"0000extra", &refs).is_err());
        assert!(splice_ls_refs(&pkt_line(b"aaaa refs/heads/main\n"), &refs).is_err());
    }

    #[test]
    fn upload_pack_haves_deduplicates_and_caps_client_oids() {
        let mut lines = vec![
            "command=fetch".to_string(),
            "0001".to_string(),
            format!("want {}", "a".repeat(40)),
        ];
        for i in 0..(MAX_UPLOAD_PACK_HAVES + 50) {
            let oid = format!("{i:040x}");
            lines.push(format!("have {oid}"));
            lines.push(format!("have {oid}"));
        }
        lines.push("done".to_string());
        lines.push("0000".to_string());
        let refs = lines.iter().map(String::as_str).collect::<Vec<_>>();
        let body = request(&refs);
        let haves = GitProtocol::V2.upload_pack_haves(&body).unwrap().unwrap();
        assert_eq!(haves.len(), MAX_UPLOAD_PACK_HAVES);
        assert_eq!(haves.first().unwrap(), &format!("{:040x}", 0));
    }
}
