use crate::repetitive_diff::repetitive_hunks;
use imara_diff::{Algorithm, Diff, Hunk, Interner, NoSliderHeuristic, Token, TokenSource};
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

fn settled_hunks(base: &[Token], side: &[Token], num_tokens: u32) -> Vec<Hunk> {
    let mut diff = Diff::default();
    diff.compute_with(Algorithm::Histogram, base, side, num_tokens);
    diff.postprocess_with(base, side, NoSliderHeuristic);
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

pub(crate) fn merge_lines(base: &[u8], ours: &[u8], theirs: &[u8]) -> LineMerge {
    let mut interner = Interner::new(base.len() / 32 + ours.len() / 32 + theirs.len() / 32 + 16);
    let base_tokens = intern_lines(&mut interner, base);
    let ours_tokens = intern_lines(&mut interner, ours);
    let theirs_tokens = intern_lines(&mut interner, theirs);
    let num_tokens = interner.num_tokens();
    let ours_hunks = settled_hunks(&base_tokens, &ours_tokens, num_tokens);
    let theirs_hunks = settled_hunks(&base_tokens, &theirs_tokens, num_tokens);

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
                    return LineMerge::Conflict;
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
    let mut bytes = Vec::with_capacity(ours.len().max(theirs.len()));
    for token in merged {
        bytes.extend_from_slice(interner[token]);
    }
    LineMerge::Clean(bytes)
}
