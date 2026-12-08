use crate::support::{delete, upsert, zone};
use scope_vcs::{
    NativeRequestRevisionRequest, ObjectId, line_changes, native_main_oid, native_revision_oid,
};
use std::collections::BTreeMap;

fn is_oid(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[test]
fn native_main_oids_are_deterministic_git_shaped_and_track_every_visible_zone() {
    let (public, private) = (zone("public"), zone("private"));
    let manifest = ObjectId::from_bytes([7; 32]);
    let main = |public_seq, private_seq| {
        native_main_oid(
            "inc",
            [
                (&public, public_seq, Some(&manifest)),
                (&private, private_seq, None),
            ],
        )
    };
    let oid = main(2, 1).unwrap();
    assert!(is_oid(&oid), "{oid}");
    assert_eq!(main(2, 1), main(2, 1));
    assert_eq!(
        native_main_oid("inc", [(&private, 1, None), (&public, 2, Some(&manifest))]),
        Some(oid.clone())
    );
    assert_ne!(main(3, 1), Some(oid.clone()));
    assert_ne!(main(2, 2), Some(oid.clone()));
    assert_ne!(
        native_main_oid(
            "other",
            [(&public, 2, Some(&manifest)), (&private, 1, None)]
        ),
        Some(oid)
    );
    assert_eq!(main(0, 0), None);
    assert_eq!(
        main(2, 0),
        native_main_oid("inc", [(&public, 2, Some(&manifest))])
    );
}

#[test]
fn native_revision_oids_cover_base_ops_and_message() {
    let base = BTreeMap::from([(zone("public"), 3)]);
    let ops = vec![upsert("/b.txt", b"b"), delete("/a.txt")];
    let oid = native_revision_oid("inc", "req_1", &base, &ops, "first");
    assert!(is_oid(&oid), "{oid}");
    let reversed = ops.iter().rev().cloned().collect::<Vec<_>>();
    assert_eq!(
        native_revision_oid("inc", "req_1", &base, &reversed, "first"),
        oid
    );
    let moved = BTreeMap::from([(zone("public"), 4)]);
    for changed in [
        native_revision_oid("inc", "req_2", &base, &ops, "first"),
        native_revision_oid("inc", "req_1", &moved, &ops, "first"),
        native_revision_oid("inc", "req_1", &base, &ops[..1], "first"),
        native_revision_oid("inc", "req_1", &base, &ops, "second"),
    ] {
        assert_ne!(changed, oid);
    }
}

#[test]
fn line_changes_count_text_hunks_and_refuse_binary() {
    assert_eq!(line_changes(b"a\nb\nc\n", b"a\nB\nc\nd\n"), Some((2, 1)));
    assert_eq!(line_changes(b"", b"one\ntwo\n"), Some((2, 0)));
    assert_eq!(line_changes(b"same\n", b"same\n"), Some((0, 0)));
    assert_eq!(line_changes(b"text\n", b"\0binary"), None);
}

#[test]
fn native_request_revision_requests_default_optional_fields() {
    let body = serde_json::json!({"ops": [{"op": "delete", "path": "/a.txt"}]});
    let request: NativeRequestRevisionRequest = serde_json::from_value(body).unwrap();
    assert!(request.base_zone_seqs.is_empty() && request.uploaded_objects.is_empty());
    assert_eq!(request.message, "");
    assert_eq!(request.expected_base_version, None);
    assert_eq!(request.base_revision_id, None);
    let encoded = serde_json::to_value(&request).unwrap();
    assert!(encoded.get("base_revision_id").is_none(), "{encoded}");
}
