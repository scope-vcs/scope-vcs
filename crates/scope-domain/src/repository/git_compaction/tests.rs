use super::*;
use crate::repository::git::{
    RequestPackScope,
    fixtures::{main_pack, segment},
};

const BUCKET: u64 = 1_280;
const FROZEN: u64 = BUCKET / 2;

fn sized(mut pack: GitPoolPack, bytes: u64) -> GitPoolPack {
    if let GitPoolPackStorage::Segment(segment) = &mut pack.storage {
        segment.plaintext_bytes = bytes;
    }
    pack
}

fn sized_main(first_sequence: u64, last_sequence: u64, bytes: u64) -> GitPoolPack {
    sized(main_pack(first_sequence, last_sequence), bytes)
}

fn request_pack(revision: u64) -> GitPoolPack {
    let mut prerequisites = vec![format!("main-{revision}")];
    if revision > 1 {
        prerequisites.push(format!("rev-{}", revision - 1));
    }
    GitPoolPack {
        id: format!("request-pack-{revision}"),
        owner: GitPoolPackOwner::Request {
            request_id: "request".to_string(),
            scope: RequestPackScope::Full,
            earlier_heads: Vec::new(),
        },
        head_oid: format!("rev-{revision}"),
        prerequisites,
        storage: GitPoolPackStorage::Segment(segment(revision, revision)),
    }
}

fn request_chain(revisions: std::ops::RangeInclusive<u64>) -> Vec<GitPoolPack> {
    revisions.map(request_pack).collect()
}

fn apply(packs: &mut Vec<GitPoolPack>, plan: &GitCompactionPlan) -> u64 {
    let selected = plan.selected_packs();
    let id = format!(
        "compacted-{}-{}",
        selected[0].id,
        selected[selected.len() - 1].id
    );
    let start = packs
        .iter()
        .position(|pack| pack.id == selected[0].id)
        .unwrap();
    let bytes = selected
        .iter()
        .map(|pack| pack.storage.stored_bytes())
        .sum::<u64>();
    let mut compacted = segment(0, 0);
    compacted.segment_id = id;
    compacted.plaintext_bytes = bytes;
    let replacement = plan.replacement(compacted).unwrap();
    packs.splice(start..start + selected.len(), [replacement]);
    bytes
}

fn compact_main(packs: &mut Vec<GitPoolPack>, max_source_bytes: u64) -> (usize, u64) {
    let (mut rounds, mut rewritten) = (0, 0);
    while let Some(plan) = GitCompactionPlan::select_main(packs, max_source_bytes).unwrap() {
        rounds += 1;
        rewritten += apply(packs, &plan);
        assert!(rounds <= packs.len() + 64, "main compaction did not settle");
    }
    (rounds, rewritten)
}

fn main_layout(packs: &[GitPoolPack]) -> Vec<(u64, u64, u64)> {
    packs
        .iter()
        .map(|pack| {
            let (first, last) = pack.owner.main_sequences().unwrap();
            (first, last, pack.storage.stored_bytes())
        })
        .collect()
}

#[test]
fn main_selection_surfaces_chain_errors() {
    let mut disconnected = main_pack(3, 3);
    disconnected.prerequisites = vec!["different".to_string()];
    let mut request_owned = main_pack(2, 2);
    request_owned.owner = request_pack(2).owner;
    for (packs, expected) in [
        (
            vec![main_pack(1, 1), main_pack(3, 2)],
            GitCompactionError::InvalidRange {
                first_sequence: 3,
                last_sequence: 2,
            },
        ),
        (
            vec![main_pack(2, 2), main_pack(3, 3)],
            GitCompactionError::InvalidStart { first_sequence: 2 },
        ),
        (
            vec![main_pack(1, 2), disconnected, main_pack(4, 4)],
            GitCompactionError::DisconnectedHistory {
                previous_head_oid: "head-2".to_string(),
                next_prerequisites: vec!["different".to_string()],
            },
        ),
        (
            vec![main_pack(1, 1), main_pack(3, 3)],
            GitCompactionError::NonContiguous {
                previous_last_sequence: 1,
                next_first_sequence: 3,
            },
        ),
        (
            vec![main_pack(1, 1), request_owned],
            GitCompactionError::NotMainPack {
                pack_id: "pack-2-2".to_string(),
            },
        ),
    ] {
        assert_eq!(
            GitCompactionPlan::select_main(&packs, u64::MAX).unwrap_err(),
            expected
        );
    }
}

#[test]
fn newer_packs_roll_up_into_an_older_pack_less_than_twice_their_size() {
    for (packs, selected) in [
        (vec![sized_main(1, 1, 100)], None),
        (
            vec![sized_main(1, 1, 100), sized_main(2, 2, 60)],
            Some(0..2),
        ),
        (vec![sized_main(1, 1, 100), sized_main(2, 2, 40)], None),
        (
            vec![
                sized_main(1, 1, 400),
                sized_main(2, 2, 100),
                sized_main(3, 3, 40),
                sized_main(4, 4, 30),
            ],
            Some(1..4),
        ),
        (
            vec![
                sized_main(1, 1, 400),
                sized_main(2, 2, 100),
                sized_main(3, 3, 40),
                sized_main(4, 4, 5),
                sized_main(5, 5, 5),
            ],
            Some(3..5),
        ),
    ] {
        let plan = GitCompactionPlan::select_main(&packs, BUCKET).unwrap();
        assert_eq!(
            plan.as_ref().map(GitCompactionPlan::selected_packs),
            selected.map(|range| &packs[range])
        );
    }
}

#[test]
fn packs_below_the_rewrite_floor_always_roll_up() {
    let floor = BUCKET / 128;
    let packs = vec![sized_main(1, 1, floor - 1), sized_main(2, 2, 1)];
    let plan = GitCompactionPlan::select_main(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), packs.as_slice());

    let packs = vec![sized_main(1, 1, floor * 4), sized_main(2, 2, 1)];
    assert_eq!(
        GitCompactionPlan::select_main(&packs, BUCKET).unwrap(),
        None
    );
}

#[test]
fn frozen_base_packs_are_skipped_while_newer_packs_compact_past_them() {
    let packs = vec![
        sized_main(1, 1, FROZEN),
        sized_main(2, 2, BUCKET),
        sized_main(3, 3, 300),
        sized_main(4, 4, 200),
    ];
    let plan = GitCompactionPlan::select_main(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[2..4]);

    let packs = vec![
        sized_main(1, 1, FROZEN - 1),
        sized_main(2, 2, FROZEN - 1),
        sized_main(3, 3, 10),
    ];
    let plan = GitCompactionPlan::select_main(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[0..2]);
}

#[test]
fn a_run_sealed_behind_a_frozen_pack_collapses_within_the_bucket_cap() {
    let packs = vec![
        sized_main(1, 1, FROZEN),
        sized_main(2, 2, 600),
        sized_main(3, 3, 600),
        sized_main(4, 4, 600),
        sized_main(5, 5, FROZEN),
    ];
    let plan = GitCompactionPlan::select_main(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[1..3]);

    let mut packs = packs;
    compact_main(&mut packs, BUCKET);
    assert_eq!(
        main_layout(&packs),
        [(1, 1, FROZEN), (2, 3, 1_200), (4, 4, 600), (5, 5, FROZEN)]
    );
}

#[test]
fn only_frozen_packs_and_a_settled_tail_never_retrigger_compaction() {
    for packs in [
        vec![
            sized_main(1, 1, FROZEN),
            sized_main(2, 2, BUCKET),
            sized_main(3, 3, FROZEN + 1),
        ],
        vec![
            sized_main(1, 1, BUCKET),
            sized_main(2, 2, 600),
            sized_main(3, 3, BUCKET),
            sized_main(4, 4, 400),
            sized_main(5, 5, 100),
        ],
    ] {
        assert_eq!(
            GitCompactionPlan::select_main(&packs, BUCKET).unwrap(),
            None
        );
    }
}

#[test]
fn the_bucket_never_exceeds_128_mib_even_with_a_larger_object_limit() {
    let mib = 1024 * 1024;
    let packs = vec![sized_main(1, 1, 70 * mib), sized_main(2, 2, 1)];
    for max_source_bytes in [GIT_COMPACTION_BUCKET_BYTES, u64::MAX] {
        assert_eq!(
            GitCompactionPlan::select_main(&packs, max_source_bytes).unwrap(),
            None
        );
    }
    let packs = vec![sized_main(1, 1, 60 * mib), sized_main(2, 2, 60 * mib)];
    let plan = GitCompactionPlan::select_main(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), packs.as_slice());
}

#[test]
fn a_growing_repository_settles_into_bounded_frozen_packs_and_a_short_tail() {
    let mut packs = vec![sized_main(1, 1, 700)];
    let mut rewritten = 0;
    let mut pushed = 700;
    for sequence in 2..=2_000_u64 {
        let bytes = 1 + (sequence * 7919) % 23;
        pushed += bytes;
        let mut pack = sized_main(sequence, sequence, bytes);
        pack.prerequisites = vec![packs.last().unwrap().head_oid.clone()];
        packs.push(pack);
        let (rounds, bytes) = compact_main(&mut packs, BUCKET);
        rewritten += bytes;
        assert!(rounds <= 8, "push {sequence} needed {rounds} compactions");
        assert_eq!(
            GitCompactionPlan::select_main(&packs, BUCKET).unwrap(),
            None
        );
    }

    let layout = main_layout(&packs);
    assert!(layout.iter().all(|(_, _, bytes)| *bytes <= BUCKET));
    let frozen = layout
        .iter()
        .filter(|(_, _, bytes)| *bytes >= FROZEN)
        .count();
    let tail = layout.len() - frozen;
    assert!(frozen as u64 <= pushed / FROZEN, "{layout:?}");
    assert!(tail <= 8, "{layout:?}");
    assert!(
        rewritten <= pushed * 12,
        "rewrote {rewritten} of {pushed} bytes"
    );
}

#[test]
fn main_replacement_covers_the_selected_range_and_keeps_its_boundaries() {
    let packs = [main_pack(1, 2), main_pack(3, 3), main_pack(4, 4)];
    let plan = GitCompactionPlan::select_main(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), packs.as_slice());

    let replacement = plan.replacement(segment(1, 4)).unwrap();

    assert_eq!(
        replacement,
        GitPoolPack {
            id: "segment-1-4".to_string(),
            owner: GitPoolPackOwner::Main {
                first_sequence: 1,
                last_sequence: 4,
            },
            head_oid: "head-4".to_string(),
            prerequisites: Vec::new(),
            storage: GitPoolPackStorage::Segment(segment(1, 4)),
        }
    );
}

#[test]
fn replacement_validation_requires_the_planned_owner_and_oid_boundaries() {
    let packs = [sized_main(1, 4, BUCKET), main_pack(5, 6), main_pack(7, 8)];
    let plan = GitCompactionPlan::select_main(&packs, BUCKET)
        .unwrap()
        .unwrap();
    let valid = plan.replacement(segment(5, 8)).unwrap();
    plan.validate_replacement(&valid).unwrap();

    let mut invalid = Vec::new();
    for owner in [
        GitPoolPackOwner::Main {
            first_sequence: 6,
            last_sequence: 8,
        },
        GitPoolPackOwner::Main {
            first_sequence: 5,
            last_sequence: 7,
        },
        request_pack(1).owner,
    ] {
        invalid.push(GitPoolPack {
            owner,
            ..valid.clone()
        });
    }
    invalid.push(GitPoolPack {
        prerequisites: vec!["different".to_string()],
        ..valid.clone()
    });
    invalid.push(GitPoolPack {
        head_oid: "different".to_string(),
        ..valid.clone()
    });
    invalid.push(GitPoolPack {
        id: "other".to_string(),
        ..valid
    });
    for replacement in invalid {
        assert_eq!(
            plan.validate_replacement(&replacement).unwrap_err(),
            GitCompactionError::ReplacementBoundaryMismatch
        );
    }
}

#[test]
fn request_selection_surfaces_chain_errors() {
    let mut other_request = request_pack(2);
    other_request.owner = GitPoolPackOwner::Request {
        request_id: "other".to_string(),
        scope: RequestPackScope::Full,
        earlier_heads: Vec::new(),
    };
    let mut other_scope = request_pack(2);
    other_scope.owner = GitPoolPackOwner::Request {
        request_id: "request".to_string(),
        scope: RequestPackScope::View(crate::views::ViewId::parse("public").unwrap()),
        earlier_heads: Vec::new(),
    };
    for (packs, expected) in [
        (Vec::new(), GitCompactionError::EmptyRequestChain),
        (
            vec![request_pack(1), main_pack(1, 1)],
            GitCompactionError::NotRequestPack {
                pack_id: "pack-1-1".to_string(),
            },
        ),
        (
            vec![request_pack(1), other_request],
            GitCompactionError::MixedRequestChain {
                pack_id: "request-pack-2".to_string(),
            },
        ),
        (
            vec![request_pack(1), other_scope],
            GitCompactionError::MixedRequestChain {
                pack_id: "request-pack-2".to_string(),
            },
        ),
    ] {
        assert_eq!(
            GitCompactionPlan::select_request(&packs, u64::MAX).unwrap_err(),
            expected
        );
    }
}

#[test]
fn a_request_chain_compacts_only_once_it_exceeds_eight_packs() {
    let packs = request_chain(1..=8);
    assert!(!request_pack_chain_needs_compaction(packs.len()));
    assert_eq!(
        GitCompactionPlan::select_request(&packs, u64::MAX).unwrap(),
        None
    );

    let packs = request_chain(1..=9);
    assert!(request_pack_chain_needs_compaction(packs.len()));
    let plan = GitCompactionPlan::select_request(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), packs.as_slice());
    assert_eq!(
        plan.replacement(segment(1, 9)).unwrap(),
        GitPoolPack {
            id: "segment-1-9".to_string(),
            owner: GitPoolPackOwner::Request {
                request_id: "request".to_string(),
                scope: RequestPackScope::Full,
                earlier_heads: (1..=8).map(|revision| format!("rev-{revision}")).collect(),
            },
            head_oid: "rev-9".to_string(),
            prerequisites: (1..=9).map(|revision| format!("main-{revision}")).collect(),
            storage: GitPoolPackStorage::Segment(segment(1, 9)),
        }
    );
}

#[test]
fn request_windows_skip_frozen_packs_and_stop_at_unlinked_revisions() {
    let mut packs = request_chain(1..=12);
    packs[0] = sized(packs[0].clone(), FROZEN);
    packs[5].prerequisites = vec!["main-6".to_string(), "elsewhere".to_string()];
    let plan = GitCompactionPlan::select_request(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[5..12]);

    let mut packs = request_chain(1..=9);
    for pack in packs.iter_mut().step_by(2) {
        *pack = sized(pack.clone(), FROZEN);
    }
    assert_eq!(
        GitCompactionPlan::select_request(&packs, BUCKET).unwrap(),
        None
    );
}

#[test]
fn a_request_window_stops_before_a_revision_whose_head_it_still_needs() {
    let mut packs = request_chain(1..=10);
    packs[0] = sized(packs[0].clone(), FROZEN);
    packs[6].head_oid = "rev-1".to_string();
    packs[7].prerequisites = vec!["main-8".to_string(), "rev-1".to_string()];
    let plan = GitCompactionPlan::select_request(&packs, BUCKET)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[1..6]);
}

fn chain_pack(head: &str, prerequisites: &[&str]) -> GitPoolPack {
    GitPoolPack {
        id: format!("pack-{head}-{}", prerequisites.join("-")),
        head_oid: head.to_string(),
        prerequisites: prerequisites.iter().map(|oid| oid.to_string()).collect(),
        ..request_pack(1)
    }
}

fn padded(mut packs: Vec<GitPoolPack>) -> Vec<GitPoolPack> {
    packs.extend((1..=5).map(|padding| chain_pack(&format!("side-{padding}"), &["main"])));
    packs
}

#[test]
fn a_request_window_never_requires_a_head_that_only_its_own_heads_unlock() {
    let rewind = chain_pack("a", &["b"]);
    let original = chain_pack("a", &["main"]);
    let x = chain_pack("x", &["a"]);
    let b = chain_pack("b", &["x"]);

    let misordered = padded(vec![rewind.clone(), x.clone(), original.clone(), b.clone()]);
    assert_eq!(
        GitCompactionPlan::select_request(&misordered, u64::MAX).unwrap(),
        None
    );

    let ordered = padded(vec![original, x, b, rewind]);
    let plan = GitCompactionPlan::select_request(&ordered, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &ordered[0..4]);
    let replacement = plan.replacement(segment(9, 9)).unwrap();
    assert_eq!(replacement.prerequisites, ["main"]);
    assert_eq!(
        replacement.provided_heads().collect::<BTreeSet<_>>(),
        BTreeSet::from(["a", "b", "x"])
    );
}

#[test]
fn a_cyclic_window_truncates_to_its_longest_installable_prefix() {
    let packs = padded(vec![
        chain_pack("a", &["main"]),
        chain_pack("b", &["a"]),
        chain_pack("c", &["b", "d"]),
        chain_pack("d", &["b"]),
    ]);
    let plan = GitCompactionPlan::select_request(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    assert_eq!(plan.selected_packs(), &packs[0..2]);
}

fn unordered(id: &str, head: &str, prerequisites: &[&str]) -> UnorderedRequestPack {
    UnorderedRequestPack {
        id: id.to_string(),
        scope: RequestPackScope::Full,
        head_oid: head.to_string(),
        prerequisites: prerequisites.iter().map(|oid| oid.to_string()).collect(),
        created_at_unix: 7,
    }
}

#[test]
fn same_second_request_packs_order_by_dependencies_then_revisions() {
    let revisions = ["a", "x", "b", "a", "c"].map(str::to_string);
    let ordered = order_request_packs(
        vec![
            unordered("1-rewind", "a", &["b"]),
            unordered("2-x", "x", &["a"]),
            unordered("3-c", "c", &["main"]),
            unordered("4-original", "a", &["main"]),
            unordered("5-b", "b", &["x"]),
        ],
        &revisions,
    );
    assert_eq!(ordered, ["4-original", "2-x", "5-b", "1-rewind", "3-c"]);

    let views = order_request_packs(
        vec![
            UnorderedRequestPack {
                scope: RequestPackScope::View(crate::views::ViewId::parse("public").unwrap()),
                ..unordered("0-view", "a", &["main"])
            },
            unordered("9-full", "a", &["main"]),
        ],
        &revisions[..1],
    );
    assert_eq!(views, ["0-view", "9-full"]);
}

#[test]
fn a_compacted_request_pack_keeps_its_heads_through_later_compactions() {
    let mut packs = request_chain(1..=9);
    let plan = GitCompactionPlan::select_request(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    apply(&mut packs, &plan);
    assert_eq!(
        GitCompactionPlan::select_request(&packs, u64::MAX).unwrap(),
        None
    );
    packs.extend(request_chain(10..=17));
    let plan = GitCompactionPlan::select_request(&packs, u64::MAX)
        .unwrap()
        .unwrap();
    apply(&mut packs, &plan);

    let [compacted] = packs.as_slice() else {
        panic!("expected one compacted request pack, found {packs:?}");
    };
    assert_eq!(compacted.head_oid, "rev-17");
    assert_eq!(
        compacted.provided_heads().collect::<BTreeSet<_>>(),
        (1..=17)
            .map(|revision| format!("rev-{revision}"))
            .collect::<BTreeSet<_>>()
            .iter()
            .map(String::as_str)
            .collect()
    );
    assert!(
        compacted
            .prerequisites
            .iter()
            .all(|oid| oid.starts_with("main-"))
    );
}

#[test]
fn request_compaction_settles_after_every_push() {
    let mut packs = Vec::new();
    let mut compactions = 0;
    for revision in 1..=50 {
        packs.push(request_pack(revision));
        while let Some(plan) = GitCompactionPlan::select_request(&packs, u64::MAX).unwrap() {
            compactions += 1;
            apply(&mut packs, &plan);
        }
        assert!(packs.len() <= REQUEST_PACK_CHAIN_LIMIT);
    }
    assert_eq!(compactions, 6);
    assert_eq!(packs.len(), 2);
}
