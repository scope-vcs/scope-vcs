use crate::support::{entry, upsert, view, zone};
use scope_vcs::{
    ChangeId, DeltaOp, ManifestChunkPage, ManifestChunking, NATIVE_PROTOCOL_VERSION, OpenPage,
    OpenPages, OpenRequest, OpenResponse, VcsError, ZoneDelta, ZoneFrontierSummary, ZoneManifest,
    chunked_manifest_root, concat_chunks, group_ops_by_chunk, manifest_id, owning_chunk,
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

fn delta(ops: Vec<DeltaOp>) -> ZoneDelta {
    ZoneDelta {
        zone_seq: 2,
        change_id: ChangeId::from_bytes([1; 16]),
        parent_seq: 1,
        author_id: "owner".into(),
        message: "change".into(),
        occurred_at_unix: 0,
        ops,
    }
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
fn manifests_split_rechunk_and_group_ops_by_chunk() {
    let manifest = numbered(10);
    assert!(SMALL.should_chunk(manifest.len()) && !SMALL.should_chunk(4));
    let chunks = SMALL.split(String::new(), manifest.clone());
    assert_eq!(
        chunks.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
        ["", "/f003.txt", "/f006.txt", "/f009.txt"]
    );
    assert_eq!(
        chunks.iter().map(|c| c.manifest.len()).collect::<Vec<_>>(),
        [3, 3, 3, 1]
    );
    assert_eq!(
        concat_chunks(chunks.into_iter().map(|c| c.manifest).collect()).unwrap(),
        manifest
    );

    let keys = ["", "/f003.txt", "/f006.txt"].map(String::from);
    assert_eq!(owning_chunk(&keys, "/a"), 0);
    assert_eq!(owning_chunk(&keys, "/f003.txt"), 1);
    assert_eq!(owning_chunk(&keys, "/f005.txt"), 1);
    assert_eq!(owning_chunk(&keys, "/zzz"), 2);

    assert!(
        SMALL
            .rechunk("/f003.txt".into(), ZoneManifest::empty())
            .is_empty()
    );
    let first = SMALL.rechunk(String::new(), ZoneManifest::empty());
    assert_eq!(first.len(), 1);
    assert!(first[0].manifest.is_empty());
    let zero_target = ManifestChunking {
        target_entries: 0,
        max_entries: 2,
        threshold_entries: 2,
    };
    assert_eq!(zero_target.split(String::new(), numbered(5)).len(), 5);

    let groups = group_ops_by_chunk(
        &["", "/m"].map(String::from),
        &delta(vec![
            upsert("/a.txt", b"a"),
            upsert("/b.txt", b"b"),
            upsert("/n.txt", b"n"),
        ]),
    )
    .unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|(i, g)| (*i, g.ops.len()))
            .collect::<Vec<_>>(),
        [(0, 2), (1, 1)]
    );
    assert!(group_ops_by_chunk(&keys, &delta(Vec::new())).is_err());
    assert_eq!(
        chunked_manifest_root(&[
            scope_vcs::ObjectId::from_bytes([0x11; 32]),
            scope_vcs::ObjectId::from_bytes([0x22; 32]),
        ])
        .to_hex(),
        "20b4becb76597253ca757c7e2047ba36d8dde3d768f08d8d8679131c3aecdd3a"
    );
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
