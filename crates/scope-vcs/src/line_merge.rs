use crate::{
    line_search::MergeWork, repetitive_diff::repetitive_hunks, settled_diff::settled_hunks,
};
use imara_diff::{Algorithm, Diff, Hunk, Interner, Token, TokenSource};
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineMerge {
    Clean(Vec<u8>),
    Conflict,
}

const BINARY_SNIFF_BYTES: usize = 8000;
const MAX_HISTOGRAM_LINES: usize = 3_000;

pub(crate) fn looks_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0)
}

fn intern_lines<'a>(interner: &mut Interner<&'a [u8]>, bytes: &'a [u8]) -> Vec<Token> {
    bytes.tokenize().map(|line| interner.intern(line)).collect()
}

fn hunks(algorithm: Algorithm, before: &[Token], after: &[Token], num_tokens: u32) -> Vec<Hunk> {
    let mut diff = Diff::default();
    diff.compute_with(algorithm, before, after, num_tokens);
    diff.hunks().collect()
}

fn side_range(hunks: &[Hunk], region: &Range<u32>) -> Option<Range<u32>> {
    let first = hunks.first()?;
    let last = hunks.last()?;
    let start = first.after.start - (first.before.start - region.start);
    let end = last.after.end + (region.end - last.before.end);
    Some(start..end)
}

fn take_overlapping(hunks: &[Hunk], cursor: &mut usize, end: &mut u32) -> bool {
    let mut grew = false;
    while let Some(hunk) = hunks.get(*cursor) {
        if hunk.before.start > *end {
            break;
        }
        *end = (*end).max(hunk.before.end);
        *cursor += 1;
        grew = true;
    }
    grew
}

pub fn line_changes(before: &[u8], after: &[u8]) -> Option<(u64, u64)> {
    if looks_binary(before) || looks_binary(after) {
        return None;
    }
    crate::line_room::with_room_for_lines(&[before, after], || {
        let mut interner = Interner::new(before.len() / 32 + after.len() / 32 + 16);
        let before_tokens = intern_lines(&mut interner, before);
        let after_tokens = intern_lines(&mut interner, after);
        let num_tokens = interner.num_tokens();
        let algorithm = if before_tokens.len().max(after_tokens.len()) > MAX_HISTOGRAM_LINES {
            Algorithm::Myers
        } else {
            Algorithm::Histogram
        };
        repetitive_hunks(&before_tokens, &after_tokens, num_tokens)
            .unwrap_or_else(|| hunks(algorithm, &before_tokens, &after_tokens, num_tokens))
            .iter()
            .fold((0, 0), |(additions, deletions), hunk| {
                (
                    additions + u64::from(hunk.after.end - hunk.after.start),
                    deletions + u64::from(hunk.before.end - hunk.before.start),
                )
            })
    })
    .ok()
}

fn only_hunks_differ(base: &[Token], side: &[Token], hunks: &[Hunk]) -> bool {
    let (mut before, mut after) = (0, 0);
    let end = Hunk {
        before: base.len() as u32..base.len() as u32,
        after: side.len() as u32..side.len() as u32,
    };
    hunks.iter().chain([&end]).all(|hunk| {
        let kept = base.get(before..hunk.before.start as usize);
        let same = side.get(after..hunk.after.start as usize);
        (before, after) = (hunk.before.end as usize, hunk.after.end as usize);
        kept.is_some() && kept == same
    })
}

pub(crate) fn merge_lines(
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    work: &mut MergeWork,
) -> LineMerge {
    let lines = [base, ours, theirs]
        .iter()
        .map(|file| 1 + file.iter().filter(|byte| **byte == b'\n').count())
        .sum();
    if work.read_lines(lines).is_none() {
        return LineMerge::Conflict;
    }
    let mut interner = Interner::new(base.len() / 32 + ours.len() / 32 + theirs.len() / 32 + 16);
    let base_tokens = intern_lines(&mut interner, base);
    let ours_tokens = intern_lines(&mut interner, ours);
    let theirs_tokens = intern_lines(&mut interner, theirs);
    let sides = [&ours_tokens[..], &theirs_tokens];
    let merged = work.for_file(lines, |work| {
        let mut merge = |recheck| {
            let (hunks, shifted) =
                settled_hunks(&base_tokens, sides, interner.num_tokens(), work, recheck)?;
            Some((merge_hunks(&base_tokens, sides, hunks)?, shifted))
        };
        let (result, shifted) = merge(false)?;
        if shifted && merge(true)?.0 != result {
            return None;
        }
        Some(result)
    });
    let Some(merged) = merged else {
        return LineMerge::Conflict;
    };
    let mut bytes = Vec::with_capacity(ours.len().max(theirs.len()));
    for token in merged {
        bytes.extend_from_slice(interner[token]);
    }
    LineMerge::Clean(bytes)
}

fn merge_hunks(
    base_tokens: &[Token],
    [ours_tokens, theirs_tokens]: [&[Token]; 2],
    [ours_hunks, theirs_hunks]: [Vec<Hunk>; 2],
) -> Option<Vec<Token>> {
    if !only_hunks_differ(base_tokens, ours_tokens, &ours_hunks)
        || !only_hunks_differ(base_tokens, theirs_tokens, &theirs_hunks)
    {
        return None;
    }

    let mut merged: Vec<Token> = Vec::with_capacity(base_tokens.len().max(ours_tokens.len()));
    let (mut next_ours, mut next_theirs, mut base_pos) = (0, 0, 0_u32);
    loop {
        let start = match (ours_hunks.get(next_ours), theirs_hunks.get(next_theirs)) {
            (Some(left), Some(right)) => left.before.start.min(right.before.start),
            (Some(hunk), None) | (None, Some(hunk)) => hunk.before.start,
            (None, None) => break,
        };
        let (first_ours, first_theirs) = (next_ours, next_theirs);
        let mut end = start;
        while take_overlapping(&ours_hunks, &mut next_ours, &mut end)
            | take_overlapping(&theirs_hunks, &mut next_theirs, &mut end)
        {}
        merged.extend_from_slice(&base_tokens[base_pos as usize..start as usize]);
        let region = start..end;
        let ours_side = side_range(&ours_hunks[first_ours..next_ours], &region);
        let theirs_side = side_range(&theirs_hunks[first_theirs..next_theirs], &region);
        let chosen = match (ours_side, theirs_side) {
            (Some(ours_range), Some(theirs_range)) => {
                let left = &ours_tokens[ours_range.start as usize..ours_range.end as usize];
                let right = &theirs_tokens[theirs_range.start as usize..theirs_range.end as usize];
                if left != right {
                    return None;
                }
                left
            }
            (Some(range), None) => &ours_tokens[range.start as usize..range.end as usize],
            (None, Some(range)) => &theirs_tokens[range.start as usize..range.end as usize],
            (None, None) => &base_tokens[region.start as usize..region.end as usize],
        };
        merged.extend_from_slice(chosen);
        base_pos = end;
    }
    merged.extend_from_slice(&base_tokens[base_pos as usize..]);
    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shifted_replacement_cannot_silently_reverse_two_insertions() {
        let base = b"start\n.\n.\n.\n.\n.\n.\n";
        let main = b"start\n.\n.\nsave\n.\n.\n.\n.\n";
        let request = b".\n.\n.\nquit\n.\n.\n.\n.\n.\n";
        for (left, right) in [(main.as_slice(), request.as_slice()), (request, main)] {
            assert_eq!(
                merge_lines(base, left, right, &mut MergeWork::default()),
                LineMerge::Conflict
            );
        }
    }

    #[test]
    fn lines_kept_by_both_sides_are_compared_again() {
        let lines = |lines: [u32; 4]| lines.map(Token);
        let (base, side) = (lines([1, 2, 3, 4]), lines([1, 9, 3, 4]));
        let differ = |before: Range<u32>, after: Range<u32>| {
            only_hunks_differ(&base, &side, &[Hunk { before, after }])
        };
        assert!(differ(1..2, 1..2));
        assert!(differ(0..4, 0..4));
        assert!(!only_hunks_differ(&base, &side, &[]));
        assert!(!differ(2..3, 2..3));
        assert!(!differ(1..2, 1..3));
        assert!(!differ(1..5, 1..5));

        let merge = |hunks| merge_hunks(&base, [&side, &lines([1, 2, 3, 8])], hunks);
        let changed = |line: u32| {
            vec![Hunk {
                before: line..line + 1,
                after: line..line + 1,
            }]
        };
        let merged = Some(lines([1, 9, 3, 8]).to_vec());
        assert_eq!(merge([changed(1), changed(3)]), merged);
        assert_eq!(merge([vec![], changed(3)]), None);
        assert_eq!(merge([changed(1), vec![]]), None);
    }
}
