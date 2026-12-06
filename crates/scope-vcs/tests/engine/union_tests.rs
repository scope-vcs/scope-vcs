use crate::support::{manifest, partner_views, path, view, zone};
use scope_domain::views::{Views, ZoneId};
use scope_vcs::{VcsError, ZoneManifest, union_view_manifests};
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
