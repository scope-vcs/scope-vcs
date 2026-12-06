use crate::support::{ManifestHistory, delete, manifest, partner_config, path, upsert, view};
use scope_domain::policy::ScopePath;
use scope_vcs::{
    DeltaOp, FileMode, MergeConflictKind, ObjectId, PathRejectionReason, VcsError, ZoneManifest,
    ZoneMergeOutcome, authorize_op, blob_id, merge_zone_deltas,
};
use std::{cell::Cell, collections::HashMap};

const BASE: &[u8] = b"one\ntwo\nthree\nfour\nfive\n";
const MAIN: &[u8] = b"ONE\ntwo\nthree\nfour\nfive\n";
const REQUEST: &[u8] = b"one\ntwo\nthree\nfour\nFIVE\n";
const REQUEST_CLASH: &[u8] = b"uno\ntwo\nthree\nfour\nfive\n";

struct Fixture {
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

    fn merge(&self, ops: &[DeltaOp], reads: &Cell<usize>) -> Result<ZoneMergeOutcome, VcsError> {
        self.merge_bounded(ops, u64::MAX, reads)
    }

    fn merge_bounded(
        &self,
        ops: &[DeltaOp],
        max_output_bytes: u64,
        reads: &Cell<usize>,
    ) -> Result<ZoneMergeOutcome, VcsError> {
        let history = ManifestHistory {
            base: &self.base,
            head: &self.head,
            last_modified: |path: &ScopePath| self.modified.get(path).copied(),
        };
        merge_zone_deltas(5, &history, ops, max_output_bytes, |id| {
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
    let outcome = fixture.merge(&ops, &reads).unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(outcome.ops, ops);
    assert!(outcome.conflicts.is_empty());
}

#[test]
fn concurrent_edits_to_separate_lines_merge_cleanly() {
    let fixture = Fixture::new(&[("/doc.txt", BASE)], &[("/doc.txt", MAIN)], &["/doc.txt"]);
    let reads = Cell::new(0);
    let outcome = fixture
        .merge(&[upsert("/doc.txt", REQUEST)], &reads)
        .unwrap();
    let merged = b"ONE\ntwo\nthree\nfour\nFIVE\n";
    assert_eq!(reads.get(), 3);
    assert_eq!(outcome.ops, [upsert("/doc.txt", merged)]);
    assert_eq!(
        outcome.merged_blobs.into_iter().collect::<Vec<_>>(),
        [(blob_id(merged), merged.to_vec())]
    );
}

#[test]
fn identical_three_way_merges_are_computed_once_and_deduplicated() {
    let fixture = Fixture::new(
        &[("/a.txt", BASE), ("/b.txt", BASE)],
        &[("/a.txt", MAIN), ("/b.txt", MAIN)],
        &["/a.txt", "/b.txt"],
    );
    let reads = Cell::new(0);
    let outcome = fixture
        .merge(
            &[upsert("/a.txt", REQUEST), upsert("/b.txt", REQUEST)],
            &reads,
        )
        .unwrap();
    let merged = b"ONE\ntwo\nthree\nfour\nFIVE\n";
    assert_eq!(reads.get(), 3);
    assert_eq!(
        outcome.ops,
        [upsert("/a.txt", merged), upsert("/b.txt", merged)]
    );
    assert_eq!(outcome.merged_blobs.len(), 1);
}

#[test]
fn merge_aborts_as_soon_as_merged_output_exceeds_budget() {
    let req_b: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_B\n";
    let req_c: &[u8] = b"one\ntwo\nthree\nfour\nFIVE_C\n";
    let mut fixture = Fixture::new(
        &[("/a.txt", BASE), ("/b.txt", BASE), ("/c.txt", BASE)],
        &[("/a.txt", MAIN), ("/b.txt", MAIN), ("/c.txt", MAIN)],
        &["/a.txt", "/b.txt", "/c.txt"],
    );
    fixture.blobs.insert(blob_id(req_b), req_b.to_vec());
    fixture.blobs.insert(blob_id(req_c), req_c.to_vec());
    let first_merged_len = b"ONE\ntwo\nthree\nfour\nFIVE\n".len() as u64;
    let reads = Cell::new(0);
    let error = fixture
        .merge_bounded(
            &[
                upsert("/a.txt", REQUEST),
                upsert("/b.txt", req_b),
                upsert("/c.txt", req_c),
            ],
            first_merged_len,
            &reads,
        )
        .unwrap_err();
    assert_eq!(
        error,
        VcsError::OutputLimitExceeded {
            limit: first_merged_len,
        }
    );
    assert_eq!(reads.get(), 6);
    let dedup_reads = Cell::new(0);
    let dedup = fixture
        .merge_bounded(
            &[upsert("/a.txt", REQUEST), upsert("/b.txt", REQUEST)],
            first_merged_len,
            &dedup_reads,
        )
        .unwrap();
    assert_eq!(dedup.merged_blobs.len(), 1);
    assert_eq!(dedup_reads.get(), 3);
}

#[test]
fn overlapping_edits_become_typed_conflicts() {
    let fixture = Fixture::new(&[("/doc.txt", BASE)], &[("/doc.txt", MAIN)], &["/doc.txt"]);
    let reads = Cell::new(0);
    let outcome = fixture
        .merge(
            &[
                upsert("/doc.txt", REQUEST_CLASH),
                upsert("/other.txt", b"x"),
            ],
            &reads,
        )
        .unwrap();
    assert_eq!(outcome.ops, [upsert("/other.txt", b"x")]);
    let conflict = &outcome.conflicts[0];
    assert_eq!(conflict.kind, MergeConflictKind::Content);
    assert_eq!(conflict.base.unwrap().object_id, blob_id(BASE));
    assert_eq!(conflict.ours.unwrap().object_id, blob_id(MAIN));
    assert_eq!(conflict.theirs.unwrap().object_id, blob_id(REQUEST_CLASH));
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
        .merge(&[upsert("/image.bin", request)], &reads)
        .unwrap();
    assert!(outcome.ops.is_empty() && outcome.merged_blobs.is_empty());
    assert_eq!(outcome.conflicts[0].kind, MergeConflictKind::Binary);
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
            ("/added.txt", MergeConflictKind::AddAdd),
            ("/gone.txt", MergeConflictKind::DeleteModify),
            ("/kept.txt", MergeConflictKind::ModifyDelete),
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
    let outcome = fixture.merge(&[executable], &reads).unwrap();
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
fn regular_file_converted_to_symlink_conflicts_with_content_edit() {
    let base: &[u8] = b"old-target";
    let main: &[u8] = b"new-target";
    let fixture = Fixture::new(&[("/link", base)], &[("/link", main)], &["/link"]);
    let reads = Cell::new(0);
    let to_symlink = DeltaOp::Upsert {
        path: path("/link"),
        mode: FileMode::Symlink,
        object_id: blob_id(base),
        size_bytes: base.len() as u64,
    };
    let outcome = fixture.merge(&[to_symlink], &reads).unwrap();
    assert_eq!(reads.get(), 0);
    assert!(outcome.ops.is_empty());
    assert_eq!(outcome.conflicts.len(), 1);
    assert_eq!(outcome.conflicts[0].kind, MergeConflictKind::Mode);
}

fn rejection(viewer: &str, op: DeltaOp) -> PathRejectionReason {
    authorize_op(&partner_config(), &view(viewer), &op)
        .unwrap_err()
        .reason
}

#[test]
fn requests_cannot_touch_protected_or_reserved_paths() {
    for raw in [
        "/.scope/repo.json",
        "/AGENTS.md",
        "/docs/CLAUDE.md",
        "/.SCOPE/x",
        "/.scope-workspace.json",
        "/.Scope-Workspace.JSON/inner",
    ] {
        assert_eq!(
            rejection("private", upsert(raw, b"x")),
            PathRejectionReason::ProtectedPath,
            "{raw}"
        );
    }
    assert_eq!(
        rejection("private", upsert("/.git/config", b"x")),
        PathRejectionReason::NonCanonical
    );
}

#[test]
fn restricted_views_are_rejected_by_rules_not_by_hidden_file_existence() {
    assert_eq!(
        rejection("public", delete("/partner/x.rs")),
        PathRejectionReason::OutsideView
    );
    assert_eq!(
        rejection("partner-agent", delete("/secret/never-existed")),
        PathRejectionReason::OutsideView
    );
    let config = partner_config();
    let allowed = authorize_op(
        &config,
        &view("partner-agent"),
        &upsert("/partner/x.rs", b"x"),
    );
    assert_eq!(allowed.unwrap().as_str(), "partner");
}
