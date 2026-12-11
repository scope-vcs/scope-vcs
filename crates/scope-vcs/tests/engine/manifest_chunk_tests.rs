use crate::support::{entry, view, zone};
use scope_vcs::{
    ManifestChunkPage, ManifestChunking, NATIVE_PROTOCOL_VERSION, OpenPage, OpenPages, OpenRequest,
    OpenResponse, VcsError, ZoneFrontierSummary, ZoneManifest, chunked_manifest_root, manifest_id,
};
use std::collections::BTreeMap;

const SMALL: ManifestChunking = ManifestChunking {
    target_entries: 3,
    max_entries: 4,
    threshold_entries: 4,
};

fn numbered(count: usize) -> ZoneManifest {
    ZoneManifest::from_entries(
        (0..count)
            .map(|i| entry(&format!("/f{i:03}.txt"), &[i as u8]))
            .collect(),
    )
    .unwrap()
}

fn summary(root: Option<scope_vcs::ObjectId>, head_seq: u64) -> ZoneFrontierSummary {
    ZoneFrontierSummary {
        zone: zone("public"),
        head_seq,
        manifest_id: root,
    }
}

fn page(
    zones: Vec<ZoneFrontierSummary>,
    chunks: Vec<ManifestChunkPage>,
    cursor: Option<&str>,
) -> OpenResponse {
    OpenResponse {
        policy_digest: None,
        protocol_version: NATIVE_PROTOCOL_VERSION,
        repo_id: "owner/repo".into(),
        incarnation_id: Some("inc".into()),
        view: view("public"),
        change_id: None,
        zones,
        inline_manifests: BTreeMap::new(),
        published_slabs: Vec::new(),
        manifest_chunks: chunks,
        next_manifest_cursor: cursor.map(String::from),
    }
}

fn chunk_page(index: u32, manifest: &ZoneManifest) -> ManifestChunkPage {
    ManifestChunkPage {
        zone: zone("public"),
        index,
        bytes: manifest.encode_canonical(),
    }
}

#[test]
fn open_pages_verify_chunk_roots_order_and_single_manifest_delivery() {
    let manifest = numbered(7);
    let chunks = SMALL.split(String::new(), manifest.clone());
    let root = chunked_manifest_root(&chunks.iter().map(|c| c.encode().0).collect::<Vec<_>>());
    let zones = vec![summary(Some(root), 9)];

    let mut pages = OpenPages::default();
    assert_eq!(
        pages
            .push(page(
                zones.clone(),
                vec![
                    chunk_page(0, &chunks[0].manifest),
                    chunk_page(1, &chunks[1].manifest)
                ],
                Some("public:2"),
            ))
            .unwrap(),
        OpenPage::More("public:2".into())
    );
    assert_eq!(
        pages
            .push(page(
                zones.clone(),
                vec![chunk_page(2, &chunks[2].manifest)],
                None
            ))
            .unwrap(),
        OpenPage::Complete
    );
    let assembled = pages.finish().unwrap();
    let bytes = &assembled.inline_manifests[&zone("public")];
    assert_eq!(ZoneManifest::decode_canonical(bytes).unwrap(), manifest);
    assert_eq!(assembled.zones[0].manifest_id, Some(manifest_id(bytes)));

    let mut moved = OpenPages::default();
    moved
        .push(page(
            zones.clone(),
            vec![chunk_page(0, &chunks[0].manifest)],
            Some("public:1"),
        ))
        .unwrap();
    assert_eq!(
        moved
            .push(page(vec![summary(Some(root), 10)], Vec::new(), None))
            .unwrap(),
        OpenPage::Moved
    );

    let mut policy_changed = page(zones.clone(), Vec::new(), None);
    policy_changed.policy_digest = Some("new-policy".into());
    assert_eq!(moved.push(policy_changed).unwrap(), OpenPage::Moved);

    let mut tampered = OpenPages::default();
    tampered
        .push(page(
            zones.clone(),
            vec![chunk_page(0, &chunks[0].manifest)],
            None,
        ))
        .unwrap();
    assert_eq!(
        tampered.finish().unwrap_err(),
        VcsError::Integrity("zone manifest chunks")
    );
    assert!(
        OpenPages::default()
            .push(page(zones, vec![chunk_page(1, &chunks[1].manifest)], None))
            .is_err()
    );

    let small = numbered(2);
    let small_bytes = small.encode_canonical();
    let small_root = chunked_manifest_root(&[manifest_id(&small_bytes)]);

    let mut unpaged = page(
        vec![summary(Some(manifest_id(&small_bytes)), 1)],
        Vec::new(),
        None,
    );
    unpaged
        .inline_manifests
        .insert(zone("public"), small_bytes.clone());
    let mut passthrough = OpenPages::default();
    assert_eq!(
        passthrough.push(unpaged.clone()).unwrap(),
        OpenPage::Complete
    );
    assert_eq!(passthrough.finish().unwrap(), unpaged);

    let mut missing = OpenPages::default();
    missing
        .push(page(vec![summary(Some(small_root), 1)], Vec::new(), None))
        .unwrap();
    assert_eq!(
        missing.finish().unwrap_err(),
        VcsError::Malformed("missing zone manifest")
    );

    let mut both = page(
        vec![summary(Some(small_root), 1)],
        vec![chunk_page(0, &small)],
        None,
    );
    both.inline_manifests.insert(zone("public"), small_bytes);
    let mut doubled = OpenPages::default();
    doubled.push(both).unwrap();
    assert_eq!(
        doubled.finish().unwrap_err(),
        VcsError::Malformed("zone manifest sent both inline and paged")
    );

    let mut empty = OpenPages::default();
    empty
        .push(page(vec![summary(None, 0)], Vec::new(), None))
        .unwrap();
    assert!(empty.finish().is_ok());

    let legacy: OpenRequest =
        serde_json::from_str(r#"{"ref_name":"main","include_history":true}"#).unwrap();
    assert_eq!(legacy, OpenRequest::head(true));
    assert!(
        serde_json::to_value(OpenRequest::head(false))
            .unwrap()
            .get("manifest_cursor")
            .is_none()
    );
}
