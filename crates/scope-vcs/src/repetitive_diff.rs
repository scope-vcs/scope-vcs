use imara_diff::{Algorithm, Diff, Hunk, Token};
use std::{iter::once, ops::Range};

pub(crate) const MAX_LOOK_BACK_STEPS: usize = 5_000_000;
const MAX_LINES_BETWEEN_MARKERS: usize = 250;

pub(crate) fn repetitive_hunks(
    before: &[Token],
    after: &[Token],
    num_tokens: u32,
) -> Option<Vec<Hunk>> {
    let (start, before, after) = without_common_ends(before, after);
    let slowest =
        look_back_steps(before, after, num_tokens).max(look_back_steps(after, before, num_tokens));
    if slowest <= MAX_LOOK_BACK_STEPS {
        return None;
    }
    let markers = Markers::new(before.len().min(after.len()), num_tokens);
    let mut diff = Diff::default();
    diff.compute_with(
        Algorithm::Myers,
        &markers.added_to(before),
        &markers.added_to(after),
        markers.tokens.end,
    );
    let mut hunks: Vec<Hunk> = Vec::new();
    for hunk in diff.hunks() {
        let before = markers.lines(hunk.before, start, before.len());
        let after = markers.lines(hunk.after, start, after.len());
        match hunks.last_mut() {
            _ if before.is_empty() && after.is_empty() => {}
            Some(last) if last.before.end == before.start && last.after.end == after.start => {
                last.before.end = before.end;
                last.after.end = after.end;
            }
            _ => hunks.push(Hunk { before, after }),
        }
    }
    Some(hunks)
}

pub(crate) fn without_common_ends<'a>(
    before: &'a [Token],
    after: &'a [Token],
) -> (usize, &'a [Token], &'a [Token]) {
    let same = |(left, right): &(&Token, &Token)| left == right;
    let start = before.iter().zip(after).take_while(same).count();
    let (before, after) = (&before[start..], &after[start..]);
    let ends = before.iter().rev().zip(after.iter().rev());
    let end = ends.take_while(same).count();
    (
        start,
        &before[..before.len() - end],
        &after[..after.len() - end],
    )
}

pub(crate) fn look_back_steps(lines: &[Token], other: &[Token], num_tokens: u32) -> usize {
    let mut occurrences = vec![0_usize; num_tokens as usize];
    for line in other {
        occurrences[line.0 as usize] += 1;
    }
    let frequent = 1 << (lines.len().max(1).ilog2().div_ceil(2)).min(10);
    let mut looked_back = 0;
    lines
        .iter()
        .map(|line| match occurrences[line.0 as usize] {
            0 => {
                looked_back += 1;
                0
            }
            found if found < frequent => {
                looked_back = 0;
                0
            }
            _ => {
                looked_back += 1;
                looked_back
            }
        })
        .sum()
}

struct Markers {
    tokens: Range<u32>,
    lines_between: usize,
}

impl Markers {
    fn new(shorter_file_lines: usize, num_tokens: u32) -> Self {
        let lines_between = (shorter_file_lines / 2).clamp(1, MAX_LINES_BETWEEN_MARKERS);
        let in_shorter_file = shorter_file_lines.div_ceil(lines_between) as u32;
        Self {
            tokens: num_tokens..num_tokens + in_shorter_file,
            lines_between,
        }
    }

    fn added_to(&self, lines: &[Token]) -> Vec<Token> {
        lines
            .chunks(self.lines_between)
            .zip(self.tokens.clone().cycle())
            .flat_map(|(chunk, marker)| chunk.iter().copied().chain(once(Token(marker))))
            .collect()
    }

    fn lines(&self, marked: Range<u32>, start: usize, count: usize) -> Range<u32> {
        let line = |position: u32| {
            let markers_above = position / (self.lines_between as u32 + 1);
            start as u32 + (position - markers_above).min(count as u32)
        };
        line(marked.start)..line(marked.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{line_changes, unified_diff};
    use imara_diff::InternedInput;

    fn hunks_of(before: &[&str], after: &[&str]) -> Option<Vec<Hunk>> {
        let (before, after) = (before.concat(), after.concat());
        let input = InternedInput::new(before.as_str(), after.as_str());
        repetitive_hunks(&input.before, &input.after, input.interner.num_tokens())
    }

    #[test]
    fn long_files_of_few_distinct_lines_are_compared_line_by_line() {
        let before = (0..4_000_usize)
            .map(|line| ["ok\n", "skip\n", "fail\n"][(line * line / 7) % 3])
            .collect::<Vec<_>>();
        let mut after = before.clone();
        after.splice(3_990..3_995, ["new\n"]);
        after.splice(2_000..2_000, ["new\n", "new\n"]);
        after.splice(999..1_001, ["new\n"]);
        after.remove(10);

        let hunks = hunks_of(&before, &after).unwrap();

        let mut rebuilt = before.clone();
        for hunk in hunks.iter().rev() {
            let replacement = after[hunk.after.start as usize..hunk.after.end as usize].to_vec();
            rebuilt.splice(
                hunk.before.start as usize..hunk.before.end as usize,
                replacement,
            );
        }
        assert_eq!(rebuilt, after);
        assert_eq!(
            line_changes(before.concat().as_bytes(), after.concat().as_bytes()),
            Some((4, 8))
        );
        let shown = unified_diff("a", Some(&before.concat()), Some(&after.concat()), 0);
        let changed = |mark| {
            shown
                .lines()
                .skip(2)
                .filter(|line| line.starts_with(mark))
                .count()
        };
        assert_eq!((changed('+'), changed('-')), (4, 8));
        assert_eq!(hunks_of(&before, &[&before[..], &["new\n"]].concat()), None);
    }

    #[test]
    fn marked_files_are_never_searched_far_back() {
        for (shared, before, after) in [(0, 100, 20_000), (0, 4_000, 20_000), (9_000, 300, 20_000)]
        {
            let line = |line: usize| Token((line * line / 7 % 3) as u32);
            let file = |lines: usize, shift: usize| {
                let changed = (0..lines).map(|at| line(at + shift));
                (0..shared).map(line).chain(changed).collect::<Vec<_>>()
            };
            let (before, after) = (file(before, 1), file(after, 5));
            let (_, before, after) = without_common_ends(&before, &after);
            let markers = Markers::new(before.len().min(after.len()), 3);
            let (before, after) = (markers.added_to(before), markers.added_to(after));
            let (_, before, after) = without_common_ends(&before, &after);
            for (one, other) in [(before, after), (after, before)] {
                let steps = look_back_steps(one, other, markers.tokens.end);
                assert!(
                    steps <= MAX_LOOK_BACK_STEPS,
                    "{steps} steps for {} lines next to {}",
                    one.len(),
                    other.len()
                );
            }
        }
    }
}
