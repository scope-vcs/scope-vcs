use crate::support::{delete, manifest, partner_config, path, upsert, view, zone};
use scope_domain::{policy::ScopePath, repo_config::RepoConfig};
use scope_vcs::{
    ConflictKind, DeltaOp, FileMode, ManifestHistory, ObjectId, RequestRejectionReason,
    RequestScope, VcsError, ZoneManifest, ZoneMergeOutcome, chunking::blob_id, merge_zone_deltas,
};
use std::{cell::Cell, collections::HashMap};

const BASE: &[u8] = b"one\ntwo\nthree\nfour\nfive\n";
const MAIN: &[u8] = b"ONE\ntwo\nthree\nfour\nfive\n";
const REQUEST: &[u8] = b"one\ntwo\nthree\nfour\nFIVE\n";
const REQUEST_CLASH: &[u8] = b"uno\ntwo\nthree\nfour\nfive\n";

struct Fixture {
    config: RepoConfig,
    base: ZoneManifest,
    head: ZoneManifest,
    modified: HashMap<ScopePath, u64>,
    blobs: HashMap<ObjectId, Vec<u8>>,
}

impl Fixture {
    fn new(base: &[(&str, &[u8])], head: &[(&str, &[u8])], touched_since_base: &[&str]) -> Self {
        let blobs = base
            .iter()
            .chain(head)
            .map(|(_, contents)| (blob_id(contents), contents.to_vec()))
            .chain([REQUEST, REQUEST_CLASH].map(|contents| (blob_id(contents), contents.to_vec())))
            .collect();
        Self {
            config: partner_config(),
            base: manifest(base),
            head: manifest(head),
            modified: touched_since_base
                .iter()
                .map(|raw| (path(raw), 8))
                .chain([(path("/stable.txt"), 2)])
                .collect(),
            blobs,
        }
    }

    fn merge(
        &self,
        viewer: &str,
        zone_name: &str,
        ops: &[DeltaOp],
        reads: &Cell<usize>,
    ) -> Result<ZoneMergeOutcome, VcsError> {
        let viewer = view(viewer);
        let zone_id = zone(zone_name);
        let scope = RequestScope {
            repo_config: &self.config,
            view: &viewer,
            zone: &zone_id,
        };
        let history = ManifestHistory {
            base: &self.base,
            head: &self.head,
            last_modified: |path: &ScopePath| self.modified.get(path).copied(),
        };
        merge_zone_deltas(&scope, 5, &history, ops, |id| {
            reads.set(reads.get() + 1);
            self.blobs
                .get(id)
                .cloned()
                .ok_or(VcsError::MissingObject(*id))
        })
    }
}

#[test]
fn untouched_paths_merge_in_constant_time_without_blob_reads() {
    let fixture = Fixture::new(&[("/stable.txt", BASE)], &[("/stable.txt", BASE)], &[]);
    let reads = Cell::new(0);
    let ops = [upsert("/new.txt", b"new"), upsert("/stable.txt", REQUEST)];
    let outcome = fixture.merge("public", "public", &ops, &reads).unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(outcome.blob_reads, 0);
    assert_eq!(outcome.fast_path_ops, 2);
    assert_eq!(outcome.ops, ops);
    assert!(outcome.is_clean());
}

#[test]
fn concurrent_edits_to_separate_lines_merge_cleanly() {
    let fixture = Fixture::new(&[("/doc.txt", BASE)], &[("/doc.txt", MAIN)], &["/doc.txt"]);
    let reads = Cell::new(0);
    let outcome = fixture
        .merge("public", "public", &[upsert("/doc.txt", REQUEST)], &reads)
        .unwrap();
    let merged = b"ONE\ntwo\nthree\nfour\nFIVE\n";
    assert_eq!(reads.get(), 3);
    assert_eq!(outcome.blob_reads, 3);
    assert_eq!(outcome.ops, [upsert("/doc.txt", merged)]);
    assert_eq!(outcome.merged_blobs[0].bytes, merged);
    assert_eq!(outcome.merged_blobs[0].object_id, blob_id(merged));
}

#[test]
fn overlapping_edits_become_typed_conflicts_for_drafts_and_block_main() {
    let fixture = Fixture::new(&[("/doc.txt", BASE)], &[("/doc.txt", MAIN)], &["/doc.txt"]);
    let reads = Cell::new(0);
    let outcome = fixture
        .merge(
            "public",
            "public",
            &[
                upsert("/doc.txt", REQUEST_CLASH),
                upsert("/other.txt", b"x"),
            ],
            &reads,
        )
        .unwrap();
    assert_eq!(outcome.ops, [upsert("/other.txt", b"x")]);
    let conflict = &outcome.conflicts[0];
    assert_eq!(conflict.kind, ConflictKind::Content);
    assert_eq!(conflict.base.unwrap().object_id, blob_id(BASE));
    assert_eq!(conflict.ours.unwrap().object_id, blob_id(MAIN));
    assert_eq!(conflict.theirs.unwrap().object_id, blob_id(REQUEST_CLASH));
    assert_eq!(
        outcome.into_canonical_ops(),
        Err(VcsError::UnresolvedConflicts(vec![path("/doc.txt")]))
    );
}

#[test]
fn binary_files_conflict_without_rewriting_bytes() {
    let base: &[u8] = b"\0binary base";
    let main: &[u8] = b"\0binary main";
    let request: &[u8] = b"\0binary request";
    let mut fixture = Fixture::new(
        &[("/image.bin", base)],
        &[("/image.bin", main)],
        &["/image.bin"],
    );
    fixture.blobs.insert(blob_id(request), request.to_vec());
    let reads = Cell::new(0);
    let outcome = fixture
        .merge("public", "public", &[upsert("/image.bin", request)], &reads)
        .unwrap();
    assert!(outcome.ops.is_empty() && outcome.merged_blobs.is_empty());
    assert_eq!(outcome.conflicts[0].kind, ConflictKind::Binary);
    assert_eq!(
        outcome.conflicts[0].theirs.unwrap().object_id,
        blob_id(request)
    );
}

#[test]
fn structural_conflicts_and_identical_changes_resolve_without_reads() {
    let fixture = Fixture::new(
        &[
            ("/gone.txt", BASE),
            ("/kept.txt", BASE),
            ("/same.txt", BASE),
        ],
        &[
            ("/added.txt", MAIN),
            ("/kept.txt", MAIN),
            ("/same.txt", REQUEST),
        ],
        &["/gone.txt", "/kept.txt", "/added.txt", "/same.txt"],
    );
    let reads = Cell::new(0);
    let outcome = fixture
        .merge(
            "public",
            "public",
            &[
                upsert("/added.txt", REQUEST),
                upsert("/gone.txt", REQUEST),
                delete("/kept.txt"),
                upsert("/same.txt", REQUEST),
            ],
            &reads,
        )
        .unwrap();
    assert_eq!(reads.get(), 0);
    let kinds = outcome
        .conflicts
        .iter()
        .map(|conflict| (conflict.path.as_str(), conflict.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            ("/added.txt", ConflictKind::AddAdd),
            ("/gone.txt", ConflictKind::DeleteModify),
            ("/kept.txt", ConflictKind::ModifyDelete),
        ]
    );
    assert!(outcome.ops.is_empty());
}

#[test]
fn mode_only_changes_merge_with_content_changes() {
    let fixture = Fixture::new(&[("/run.sh", BASE)], &[("/run.sh", MAIN)], &["/run.sh"]);
    let reads = Cell::new(0);
    let executable = DeltaOp::Upsert {
        path: path("/run.sh"),
        mode: FileMode::Executable,
        object_id: blob_id(BASE),
        size_bytes: BASE.len() as u64,
    };
    let outcome = fixture
        .merge("public", "public", &[executable], &reads)
        .unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(
        outcome.ops,
        [DeltaOp::Upsert {
            path: path("/run.sh"),
            mode: FileMode::Executable,
            object_id: blob_id(MAIN),
            size_bytes: MAIN.len() as u64,
        }]
    );
}

#[test]
fn requests_cannot_touch_protected_paths() {
    let fixture = Fixture::new(&[], &[], &[]);
    for raw in [
        "/.scope/repo.json",
        "/AGENTS.md",
        "/docs/CLAUDE.md",
        "/.SCOPE/x",
    ] {
        let reads = Cell::new(0);
        let rejection = fixture
            .merge("private", "public", &[upsert(raw, b"x")], &reads)
            .unwrap_err();
        let VcsError::RequestRejected(rejection) = rejection else {
            panic!("expected rejection for {raw}");
        };
        assert_eq!(rejection.reason, RequestRejectionReason::ProtectedPath);
    }
}

#[test]
fn restricted_views_are_rejected_by_rules_not_by_hidden_file_existence() {
    let fixture = Fixture::new(&[], &[], &[]);
    let reads = Cell::new(0);
    let rejected = |viewer: &str, zone_name: &str, raw: &str| match fixture.merge(
        viewer,
        zone_name,
        &[delete(raw)],
        &reads,
    ) {
        Err(VcsError::RequestRejected(rejection)) => rejection.reason,
        other => panic!("expected rejection, got {other:?}"),
    };
    assert_eq!(
        rejected("public", "partner", "/partner/x.rs"),
        RequestRejectionReason::OutsideView
    );
    assert_eq!(
        rejected("partner-agent", "private", "/secret/never-existed"),
        RequestRejectionReason::OutsideView
    );
    assert_eq!(
        rejected("partner-agent", "public", "/partner/x.rs"),
        RequestRejectionReason::ZoneMismatch
    );
    let allowed = fixture
        .merge(
            "partner-agent",
            "partner",
            &[upsert("/partner/x.rs", b"x")],
            &reads,
        )
        .unwrap();
    assert_eq!(allowed.fast_path_ops, 1);
}
