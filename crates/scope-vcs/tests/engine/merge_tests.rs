use crate::support::{ManifestHistory, delete, manifest, partner_config, path, upsert, view};
use scope_domain::policy::ScopePath;
use scope_vcs::{
    DeltaOp, FileMode, MAX_FILE_PATH_BYTES, MergeConflictKind, ObjectId, PathRejectionReason,
    VcsError, WriteTarget, ZoneManifest, ZoneMergeOutcome, authorize_op, blob_id,
    merge_zone_deltas,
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
fn additions_that_could_sit_in_two_places_are_placed_alike_on_both_sides() {
    let base: &[u8] = b"list\n\n- tea\n\n- milk\n";
    let main: &[u8] = b"list\n\n- tea\n\n- bread\n\n- milk\n";
    let same_addition: &[u8] = b"LIST\n\n- tea\n\n- bread\n\n- milk\n";
    let other_addition: &[u8] = b"LIST\n\n- tea\n\n- eggs\n\n- milk\n";
    let mut fixture = Fixture::new(&[("/doc.txt", base)], &[("/doc.txt", main)], &["/doc.txt"]);
    for request in [same_addition, other_addition] {
        fixture.blobs.insert(blob_id(request), request.to_vec());
    }
    let merge = |request| {
        fixture
            .merge(&[upsert("/doc.txt", request)], &Cell::new(0))
            .unwrap()
    };
    assert_eq!(
        merge(same_addition).ops,
        [upsert("/doc.txt", same_addition)]
    );
    let refused = merge(other_addition);
    assert!(refused.ops.is_empty());
    assert_eq!(refused.conflicts[0].kind, MergeConflictKind::Content);
}

#[test]
fn an_entry_stays_under_its_own_heading_when_main_adds_one_above() {
    let base: &[u8] = b"## 1\n\nUnreleased\n\n\n\n## 0\n\n- z\n";
    let main: &[u8] = b"## 2\n\nUnreleased\n\n\n## 1\n\nUnreleased\n\n\n## 0\n\n- z\n";
    let request: &[u8] = b"## 1\n\nUnreleased\n\n- new\n\n\n\n## 0\n\n- z\n";
    let merged: &[u8] = b"## 2\n\nUnreleased\n\n\n## 1\n\nUnreleased\n\n- new\n\n\n## 0\n\n- z\n";
    let mut fixture = Fixture::new(&[("/doc.txt", base)], &[("/doc.txt", main)], &["/doc.txt"]);
    fixture.blobs.insert(blob_id(request), request.to_vec());
    let outcome = fixture
        .merge(&[upsert("/doc.txt", request)], &Cell::new(0))
        .unwrap();
    assert_eq!(outcome.ops, [upsert("/doc.txt", merged)]);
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
fn only_first_and_owner_full_view_pushes_to_main_change_agent_files() {
    let config = partner_config();
    let with_mode = |raw: &str, mode| DeltaOp::Upsert {
        path: path(raw),
        mode,
        object_id: blob_id(b"x"),
        size_bytes: 1,
    };
    let allowed = |target: WriteTarget, viewer: &str, op: &DeltaOp| {
        target.authorize_op(&config, &view(viewer), op).is_ok()
    };
    for raw in [
        "/CLAUDE.md",
        "/docs/AGENTS.md",
        "/.claude/settings.json",
        "/apps/web/.cursor/rules/a.mdc",
        "/.github/copilot-instructions.md",
        "/.github/instructions/rust.md",
        "/.vscode/mcp.json",
    ] {
        let file = upsert(raw, b"x");
        for target in [WriteTarget::FirstMain, WriteTarget::OwnerMain] {
            assert!(allowed(target, "private", &file), "{raw}");
            assert!(!allowed(target, "public", &file), "{raw}");
            for mode in [FileMode::Executable, FileMode::Symlink] {
                let special = with_mode(raw, mode);
                assert!(!allowed(target, "private", &special), "{raw} {mode:?}");
            }
        }
        assert!(!allowed(WriteTarget::Main, "private", &file), "{raw}");
        assert!(!allowed(WriteTarget::Request, "private", &file), "{raw}");
        assert!(
            allowed(WriteTarget::OwnerMain, "private", &delete(raw)),
            "{raw}"
        );
        for (target, viewer) in [
            (WriteTarget::OwnerMain, "public"),
            (WriteTarget::FirstMain, "private"),
            (WriteTarget::Main, "private"),
            (WriteTarget::Request, "private"),
        ] {
            assert!(!allowed(target, viewer, &delete(raw)), "{viewer} {raw}");
        }
    }
    for raw in [
        "/claude.md",
        "/CLAUDE\u{200c}.md",
        "/.CLAUDE/CLAUDE.md",
        "/.claude/CLAUDE\u{200c}.md",
    ] {
        let file = upsert(raw, b"x");
        assert!(!allowed(WriteTarget::FirstMain, "private", &file), "{raw}");
        assert!(!allowed(WriteTarget::OwnerMain, "private", &file), "{raw}");
        let gone = delete(raw);
        assert!(allowed(WriteTarget::OwnerMain, "private", &gone), "{raw}");
        assert!(!allowed(WriteTarget::Main, "private", &gone), "{raw}");
    }
    for raw in [
        "/.scope/CLAUDE.md",
        "/.SCOPE/CLAUDE.md",
        "/.scope-workspace.json/CLAUDE.md",
        "/.git/CLAUDE.md",
    ] {
        for op in [upsert(raw, b"x"), delete(raw)] {
            assert!(!allowed(WriteTarget::FirstMain, "private", &op), "{raw}");
            assert!(!allowed(WriteTarget::OwnerMain, "private", &op), "{raw}");
        }
    }
}

#[test]
fn overlong_paths_can_be_read_and_deleted_but_not_written() {
    let config = partner_config();
    let longest = format!("/{}", "é/".repeat(682) + "é");
    let overlong = format!("{longest}x");
    assert_eq!(longest.len() - 1, MAX_FILE_PATH_BYTES);
    for target in [WriteTarget::Main, WriteTarget::Request] {
        let write = |op| target.authorize_op(&config, &view("private"), &op);
        assert!(write(upsert(&longest, b"x")).is_ok());
        assert!(write(delete(&overlong)).is_ok());
        let refused = write(upsert(&overlong, b"x")).unwrap_err();
        assert_eq!(refused.reason, PathRejectionReason::TooLong);
        assert!(refused.to_string().len() < 400, "{refused}");
    }
    assert!(authorize_op(&config, &view("private"), &upsert(&overlong, b"x")).is_ok());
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

#[test]
fn long_files_merge_whatever_room_the_caller_has_left() {
    const IN_CHILD: &str = "SCOPE_MERGE_LONG_FILES";
    if std::env::var_os(IN_CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "merge_tests::long_files_merge_whatever_room_the_caller_has_left",
                "--test-threads=1",
            ])
            .env(IN_CHILD, "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        return;
    }
    let book = |heading: &str| {
        (1..=200_usize)
            .map(|chapter| {
                let lines = (0..chapter)
                    .map(|line| format!("{chapter}.{line}\n"))
                    .collect::<String>();
                format!("{heading} {chapter}\n{lines}")
            })
            .collect::<String>()
            .into_bytes()
    };
    let (base, request) = (book("Chapter"), book("Part"));
    let ending = |book: &[u8]| [book, b"The end\n"].concat();
    let (main, merged) = (ending(&base), ending(&request));
    let ops = std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut fixture = Fixture::new(
                &[("/doc.txt", &base)],
                &[("/doc.txt", &main)],
                &["/doc.txt"],
            );
            let op = upsert("/doc.txt", &request);
            fixture.blobs.insert(blob_id(&request), request);
            fixture.merge(&[op], &Cell::new(0)).unwrap().ops
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(ops, [upsert("/doc.txt", &merged)]);
}
