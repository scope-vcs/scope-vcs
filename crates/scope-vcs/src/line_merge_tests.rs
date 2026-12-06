use super::{LineMerge, looks_binary, merge_lines};

fn clean(base: &str, ours: &str, theirs: &str) -> String {
    match merge_lines(base.as_bytes(), ours.as_bytes(), theirs.as_bytes()) {
        LineMerge::Clean(bytes) => String::from_utf8(bytes).unwrap(),
        LineMerge::Conflict => panic!("expected a clean merge"),
    }
}

#[test]
fn disjoint_insertions_and_deletions_combine() {
    assert_eq!(
        clean(
            "a\nb\nc\nd\ne\n",
            "head\na\nb\nc\nd\ne\n",
            "a\nb\nc\nd\ne\ntail\n"
        ),
        "head\na\nb\nc\nd\ne\ntail\n"
    );
    assert_eq!(
        clean("a\nb\nc\nd\ne\n", "a\nc\nd\ne\n", "a\nb\nc\nd\nE\n"),
        "a\nc\nd\nE\n"
    );
}

#[test]
fn identical_changes_on_both_sides_apply_once() {
    assert_eq!(clean("a\nb\nc\n", "a\nB\nc\n", "a\nB\nc\n"), "a\nB\nc\n");
}

#[test]
fn overlapping_or_adjacent_changes_conflict() {
    assert_eq!(
        merge_lines(b"a\nb\nc\n", b"a\nX\nc\n", b"a\nY\nc\n"),
        LineMerge::Conflict
    );
    assert_eq!(
        merge_lines(b"a\nb\nc\nd\n", b"a\nB\nc\nd\n", b"a\nb\nC\nd\n"),
        LineMerge::Conflict
    );
}

#[test]
fn nul_bytes_mark_binary_content() {
    assert!(looks_binary(b"PNG\0data"));
    assert!(!looks_binary(b"plain text\n"));
}
