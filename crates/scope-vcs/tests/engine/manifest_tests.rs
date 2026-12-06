use crate::support::{delete, delta, entry, manifest, path, upsert};
use scope_vcs::{
    ManifestChange, ManifestLayout, ShardPolicy, StoredManifest, VcsError, ZoneDelta, ZoneManifest,
    manifest_store::{ManifestRoot, diff_sharded, load_manifest, open_manifest_root},
};
use std::{cell::Cell, collections::HashMap};

fn large_manifest(count: usize) -> ZoneManifest {
    ZoneManifest::from_entries(
        (0..count)
            .map(|index| {
                entry(
                    &format!("/src/module_{index:05}.rs"),
                    format!("body {index}").as_bytes(),
                )
            })
            .collect(),
    )
    .unwrap()
}

fn test_policy() -> ShardPolicy {
    ShardPolicy {
        threshold_entries: 100,
        shard_count: 64,
    }
}

fn shard_store(stored: &StoredManifest) -> HashMap<scope_vcs::ObjectId, Vec<u8>> {
    match &stored.layout {
        ManifestLayout::Sharded { shards, .. } => shards
            .iter()
            .map(|shard| (shard.id, shard.payload.clone()))
            .collect(),
        ManifestLayout::Flat => HashMap::new(),
    }
}

#[test]
fn manifests_sort_by_path_bytes_and_reject_shadowed_paths() {
    let sorted = manifest(&[("/b", b"2"), ("/a-z", b"1"), ("/a/c", b"3")]);
    let paths = sorted
        .entries()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["/a-z", "/a/c", "/b"]);
    assert_eq!(
        ZoneManifest::from_entries(vec![entry("/a", b"1"), entry("/a/b", b"2")]),
        Err(VcsError::OverlappingPath(path("/a")))
    );
    assert_eq!(
        ZoneManifest::from_entries(vec![entry("/a", b"1"), entry("/a", b"2")]),
        Err(VcsError::OverlappingPath(path("/a")))
    );
}

#[test]
fn applying_a_delta_upserts_and_deletes_in_sorted_order() {
    let base = manifest(&[("/a", b"1"), ("/c", b"3"), ("/e", b"5")]);
    let next = base
        .apply_delta(&delta(
            4,
            vec![upsert("/d", b"4"), delete("/a"), upsert("/c", b"33")],
        ))
        .unwrap();
    assert_eq!(next, manifest(&[("/c", b"33"), ("/d", b"4"), ("/e", b"5")]));
    let changes = base.diff(&next);
    assert_eq!(changes.len(), 3);
    assert!(matches!(&changes[0], ManifestChange::Removed(entry) if entry.path == path("/a")));
    assert!(
        matches!(&changes[1], ManifestChange::Modified { after, .. } if after.path == path("/c"))
    );
    assert!(matches!(&changes[2], ManifestChange::Added(entry) if entry.path == path("/d")));
}

#[test]
fn invalid_deltas_are_rejected() {
    let base = manifest(&[("/a", b"1")]);
    assert!(matches!(
        base.apply_delta(&delta(0, vec![delete("/missing")])),
        Err(VcsError::InvalidDelta(_))
    ));
    assert_eq!(
        base.apply_delta(&delta(0, vec![upsert("/a/child", b"x")])),
        Err(VcsError::OverlappingPath(path("/a/child")))
    );
    let mut skipped = delta(0, vec![upsert("/b", b"2")]);
    skipped.zone_seq = 5;
    assert!(matches!(
        base.apply_delta(&skipped),
        Err(VcsError::InvalidDelta(_))
    ));
    let replaced = base
        .apply_delta(&delta(0, vec![delete("/a"), upsert("/a/child", b"x")]))
        .unwrap();
    assert_eq!(replaced, manifest(&[("/a/child", b"x")]));
}

#[test]
fn deltas_with_noncanonical_or_root_paths_are_rejected() {
    let base = manifest(&[("/a", b"1")]);
    for raw in [
        "/../outside.txt",
        "outside.txt",
        "/a//b",
        "/a/./b",
        "/b/",
        "/",
    ] {
        let smuggled = serde_json::from_value(serde_json::json!({
            "op": "delete",
            "path": raw,
        }))
        .unwrap();
        let mut forged = delta(0, vec![smuggled]);
        assert!(
            matches!(forged.validate(), Err(VcsError::InvalidDelta(_))),
            "{raw}"
        );
        assert!(
            matches!(base.apply_delta(&forged), Err(VcsError::InvalidDelta(_))),
            "{raw}"
        );
        forged.ops = vec![upsert("/b", b"2")];
        assert!(forged.validate().is_ok());
    }
}

#[test]
fn deltas_round_trip_canonically() {
    let original = delta(9, vec![upsert("/x", b"x"), delete("/y")]);
    let decoded = ZoneDelta::decode_canonical(&original.encode_canonical()).unwrap();
    assert_eq!(decoded, original);
    assert_eq!(decoded.object_id(), original.object_id());
    let json = serde_json::to_string(&original).unwrap();
    assert_eq!(serde_json::from_str::<ZoneDelta>(&json).unwrap(), original);
}

#[test]
fn flat_manifests_round_trip_and_detect_tampering() {
    let original = manifest(&[("/README.md", b"hi"), ("/src/lib.rs", b"code")]);
    let stored = StoredManifest::store(&original, ShardPolicy::default()).unwrap();
    assert!(!stored.is_sharded());
    let loaded = load_manifest(&stored.id, &stored.root_payload, |id| {
        Err(VcsError::MissingObject(*id))
    })
    .unwrap();
    assert_eq!(loaded, original);
    let other = StoredManifest::store(&manifest(&[("/README.md", b"bye")]), ShardPolicy::default())
        .unwrap();
    assert_eq!(
        load_manifest(&stored.id, &other.root_payload, |id| Err(
            VcsError::MissingObject(*id)
        )),
        Err(VcsError::Integrity("zone manifest"))
    );
}

#[test]
fn sharded_manifests_round_trip_through_independent_shards() {
    let original = large_manifest(500);
    let stored = StoredManifest::store(&original, test_policy()).unwrap();
    let ManifestLayout::Sharded { root, shards } = &stored.layout else {
        panic!("manifest above the threshold must shard");
    };
    assert_eq!(root.entry_count, 500);
    assert_eq!(shards.len(), 64);
    let store = shard_store(&stored);
    let loaded = load_manifest(&stored.id, &stored.root_payload, |id| {
        store.get(id).cloned().ok_or(VcsError::MissingObject(*id))
    })
    .unwrap();
    assert_eq!(loaded, original);
    let flat = StoredManifest::store(&original, ShardPolicy::default()).unwrap();
    assert_ne!(flat.id, stored.id);
}

#[test]
fn sharded_diff_reads_only_changed_shards() {
    let before = large_manifest(500);
    let after = before
        .apply_delta(&delta(
            1,
            vec![
                upsert("/src/module_00007.rs", b"edited"),
                upsert("/src/zzz_new.rs", b"new"),
            ],
        ))
        .unwrap();
    let old = StoredManifest::store(&before, test_policy()).unwrap();
    let new = StoredManifest::store(&after, test_policy()).unwrap();
    let roots =
        [&old, &new].map(
            |stored| match open_manifest_root(&stored.id, &stored.root_payload) {
                Ok(ManifestRoot::Sharded(root)) => root,
                other => panic!("expected sharded root, got {other:?}"),
            },
        );
    let changed = roots[0].changed_shards(&roots[1]).unwrap();
    assert!(!changed.is_empty() && changed.len() <= 2);

    let mut store = shard_store(&old);
    store.extend(shard_store(&new));
    let loads = Cell::new(0);
    let changes = diff_sharded(&roots[0], &roots[1], |id| {
        loads.set(loads.get() + 1);
        store.get(id).cloned().ok_or(VcsError::MissingObject(*id))
    })
    .unwrap();
    assert_eq!(loads.get(), changed.len() * 2);
    assert_eq!(changes, before.diff(&after));
}
