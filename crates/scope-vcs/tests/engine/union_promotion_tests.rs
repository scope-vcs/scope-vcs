use crate::support::{manifest, partner_views, path, view, zone};
use scope_domain::views::{Views, ZoneId};
use scope_vcs::{
    ChangeId, DeltaOp, TransferContext, VcsError, ZoneManifest, ZoneSide, promote_paths,
    redact_paths, union_view_manifests,
};
use std::collections::BTreeMap;

fn zones() -> BTreeMap<ZoneId, ZoneManifest> {
    BTreeMap::from([
        (
            zone("public"),
            manifest(&[("/README.md", b"hi"), ("/src/b.rs", b"b")]),
        ),
        (
            zone("partner"),
            manifest(&[("/partner/api.rs", b"p"), ("/src/a.rs", b"a")]),
        ),
        (
            zone("private"),
            manifest(&[("/secret/key.txt", b"k"), ("/src/c.rs", b"c")]),
        ),
    ])
}

fn visible_paths(
    views: &Views,
    viewer: &str,
    manifests: &BTreeMap<ZoneId, ZoneManifest>,
) -> Vec<String> {
    union_view_manifests(views, &view(viewer), manifests)
        .unwrap()
        .into_iter()
        .map(|entry| format!("{}@{}", entry.path(), entry.zone))
        .collect()
}

fn context() -> TransferContext {
    TransferContext {
        change_id: ChangeId::from_bytes([1; 16]),
        author_id: "maintainer".into(),
        message: "move files".into(),
        occurred_at_unix: 1_700_000_000,
        source_head_seq: 10,
        target_head_seq: 20,
    }
}

#[test]
fn union_merges_zones_in_path_order_and_filters_by_view() {
    let views = partner_views();
    let manifests = zones();
    assert_eq!(
        visible_paths(&views, "private", &manifests),
        [
            "/README.md@public",
            "/partner/api.rs@partner",
            "/secret/key.txt@private",
            "/src/a.rs@partner",
            "/src/b.rs@public",
            "/src/c.rs@private",
        ]
    );
    assert_eq!(
        visible_paths(&views, "partner-agent", &manifests),
        [
            "/README.md@public",
            "/partner/api.rs@partner",
            "/src/a.rs@partner",
            "/src/b.rs@public"
        ]
    );
    assert_eq!(
        visible_paths(&views, "public", &manifests),
        ["/README.md@public", "/src/b.rs@public"]
    );
}

#[test]
fn union_rejects_paths_stored_in_two_zones() {
    let views = partner_views();
    assert_eq!(
        union_view_manifests(&views, &view("stranger"), &zones()),
        Err(VcsError::UnknownView("stranger".into()))
    );
    let mut duplicated = zones();
    duplicated.insert(zone("partner"), manifest(&[("/src/b.rs", b"other")]));
    assert_eq!(
        union_view_manifests(&views, &view("public"), &duplicated),
        Err(VcsError::OverlappingPath(path("/src/b.rs")))
    );
    let mut shadowed = zones();
    shadowed.insert(zone("partner"), manifest(&[("/src", b"file")]));
    assert!(matches!(
        union_view_manifests(&views, &view("public"), &shadowed),
        Err(VcsError::OverlappingPath(_))
    ));
}

#[test]
fn promotion_moves_entries_forward_and_preserves_object_ids() {
    let views = partner_views();
    let manifests = zones();
    let transfer = promote_paths(
        &views,
        ZoneSide {
            zone: &zone("partner"),
            manifest: &manifests[&zone("partner")],
        },
        ZoneSide {
            zone: &zone("public"),
            manifest: &manifests[&zone("public")],
        },
        &[path("/partner")],
        &context(),
    )
    .unwrap();
    assert_eq!(transfer.source_zone, zone("partner"));
    assert_eq!(transfer.source_delta.zone_seq, 11);
    assert_eq!(transfer.target_delta.parent_seq, 20);
    assert_eq!(
        transfer.source_delta.ops,
        [DeltaOp::Delete {
            path: path("/partner/api.rs")
        }]
    );
    let original = manifests[&zone("partner")]
        .get(&path("/partner/api.rs"))
        .unwrap();
    assert_eq!(
        transfer.target_delta.ops,
        [DeltaOp::Upsert {
            path: original.path.clone(),
            mode: original.mode,
            object_id: original.object_id,
            size_bytes: original.size_bytes,
        }]
    );
    let public = manifests[&zone("public")]
        .apply_delta(&transfer.target_delta)
        .unwrap();
    assert_eq!(public.get(&path("/partner/api.rs")), Some(original));
}

#[test]
fn transfers_enforce_direction_and_target_vacancy() {
    let views = partner_views();
    let manifests = zones();
    let side = |name: &str| (zone(name), manifests[&zone(name)].clone());
    let (public, public_manifest) = side("public");
    let (private, private_manifest) = side("private");
    let wrong_way = promote_paths(
        &views,
        ZoneSide {
            zone: &public,
            manifest: &public_manifest,
        },
        ZoneSide {
            zone: &private,
            manifest: &private_manifest,
        },
        &[path("/README.md")],
        &context(),
    );
    assert!(matches!(wrong_way, Err(VcsError::InvalidTransfer(_))));

    let redacted = redact_paths(
        &views,
        ZoneSide {
            zone: &public,
            manifest: &public_manifest,
        },
        ZoneSide {
            zone: &private,
            manifest: &private_manifest,
        },
        &[path("/README.md")],
        &context(),
    )
    .unwrap();
    assert_eq!(redacted.target_zone, private);

    let occupied = manifest(&[("/README.md", b"existing")]);
    assert_eq!(
        redact_paths(
            &views,
            ZoneSide {
                zone: &public,
                manifest: &public_manifest
            },
            ZoneSide {
                zone: &private,
                manifest: &occupied
            },
            &[path("/README.md")],
            &context(),
        ),
        Err(VcsError::OverlappingPath(path("/README.md")))
    );
    assert!(matches!(
        redact_paths(
            &views,
            ZoneSide {
                zone: &public,
                manifest: &public_manifest
            },
            ZoneSide {
                zone: &private,
                manifest: &private_manifest
            },
            &[path("/nothing")],
            &context(),
        ),
        Err(VcsError::InvalidTransfer(_))
    ));
}
