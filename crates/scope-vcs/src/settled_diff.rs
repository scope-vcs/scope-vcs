use crate::{
    line_search::{MergeWork, changed_lines},
    repetitive_diff::MAX_LOOK_BACK_STEPS,
};
use imara_diff::{Hunk, Token};
use std::{iter::once, ops::Range};

const MAX_REPEATS_OF_AN_ANCHOR: usize = 63;

pub(crate) fn settled_hunks(
    base: &[Token],
    sides: [&[Token]; 2],
    num_tokens: u32,
    work: &mut MergeWork,
    recheck: bool,
) -> Option<([Vec<Hunk>; 2], bool)> {
    let compare = if sides
        .iter()
        .any(|side| whole_files_are_slow_to_compare(base, side, num_tokens))
    {
        changed_lines
    } else {
        compare_whole_files
    };
    let mut shifted = false;
    let mut settled = |side| {
        let (mut removed, mut added) = compare(base, side, num_tokens, work)?;
        let mut check = recheck.then_some(&mut *work);
        shifted |= settle(
            base,
            side,
            &mut removed,
            &mut added,
            num_tokens,
            check.as_deref_mut(),
        )?;
        shifted |= settle(side, base, &mut added, &mut removed, num_tokens, check)?;
        Some(hunks(&removed, &added))
    };
    Some(([settled(sides[0])?, settled(sides[1])?], shifted))
}

fn whole_files_are_slow_to_compare(base: &[Token], side: &[Token], num_tokens: u32) -> bool {
    let mut repeats = vec![0_usize; num_tokens as usize];
    for line in base {
        repeats[line.0 as usize] += 1;
    }
    [base, side].into_iter().any(|lines| {
        let without_anchor = lines
            .iter()
            .filter(|line| repeats[line.0 as usize] > MAX_REPEATS_OF_AN_ANCHOR)
            .count();
        without_anchor.saturating_mul(lines.len()) > MAX_LOOK_BACK_STEPS
    })
}

fn compare_whole_files(
    base: &[Token],
    side: &[Token],
    num_tokens: u32,
    work: &mut MergeWork,
) -> Option<(Vec<bool>, Vec<bool>)> {
    let with_own_ends = |lines: &[Token], end: u32| {
        once(Token(end))
            .chain(lines.iter().copied())
            .chain(once(Token(end + 1)))
            .collect::<Vec<_>>()
    };
    let (mut removed, mut added) = changed_lines(
        &with_own_ends(base, num_tokens),
        &with_own_ends(side, num_tokens + 2),
        num_tokens + 4,
        work,
    )?;
    for changed in [&mut removed, &mut added] {
        changed.pop();
        changed.remove(0);
    }
    Some((removed, added))
}

fn settle(
    lines: &[Token],
    other: &[Token],
    changed: &mut [bool],
    opposite: &mut [impl Copy + Into<bool> + From<bool>],
    num_tokens: u32,
    mut recheck: Option<&mut MergeWork>,
) -> Option<bool> {
    let mut shifted = false;
    let mut run = run_from(changed, 0);
    let mut beside = run_from(opposite, 0);
    loop {
        let original = run.clone();
        let mut meets_opposite = false;
        let mut settled_len = 0;
        while run.len() != settled_len {
            settled_len = run.len();
            while run.start > 0 && lines[run.start - 1] == lines[run.end - 1] {
                (run, beside) = one_line_up(run, changed, beside, opposite);
            }
            meets_opposite = !beside.is_empty();
            while run.end < lines.len() && lines[run.start] == lines[run.end] {
                changed[run.start] = false;
                changed[run.end] = true;
                run = run.start + 1..run_from(changed, run.end).end;
                beside = run_from(opposite, beside.end + 1);
                meets_opposite |= !beside.is_empty();
            }
        }
        while meets_opposite && beside.is_empty() {
            (run, beside) = one_line_up(run, changed, beside, opposite);
        }
        if run != original && !beside.is_empty() {
            shifted = true;
            if let Some(work) = &mut recheck {
                work.compare_replacement(
                    &lines[run.clone()],
                    &other[beside.clone()],
                    num_tokens,
                    &mut changed[run.clone()],
                    &mut opposite[beside.clone()],
                )?;
            }
        }
        if run.end == lines.len() {
            return Some(shifted);
        }
        run = run_from(changed, run.end + 1);
        beside = run_from(opposite, beside.end + 1);
    }
}

fn one_line_up(
    run: Range<usize>,
    changed: &mut [bool],
    beside: Range<usize>,
    opposite: &[impl Copy + Into<bool>],
) -> (Range<usize>, Range<usize>) {
    changed[run.start - 1] = true;
    changed[run.end - 1] = false;
    (
        run_until(changed, run.start - 1).start..run.end - 1,
        run_until(opposite, beside.start - 1),
    )
}

fn run_from(changed: &[impl Copy + Into<bool>], start: usize) -> Range<usize> {
    let run = changed[start..].iter().take_while(|line| (**line).into());
    start..start + run.count()
}

fn run_until(changed: &[impl Copy + Into<bool>], end: usize) -> Range<usize> {
    let run = changed[..end]
        .iter()
        .rev()
        .take_while(|line| (**line).into());
    end - run.count()..end
}

fn hunks(removed: &[bool], added: &[bool]) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let (mut before, mut after) = (run_from(removed, 0), run_from(added, 0));
    loop {
        if !before.is_empty() || !after.is_empty() {
            hunks.push(Hunk {
                before: before.start as u32..before.end as u32,
                after: after.start as u32..after.end as u32,
            });
        }
        if before.end == removed.len() {
            return hunks;
        }
        before = run_from(removed, before.end + 1);
        after = run_from(added, after.end + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repetitive_diff::look_back_steps;
    use std::cell::Cell;

    thread_local!(static LINES_READ: Cell<usize> = const { Cell::new(0) });

    #[derive(Clone, Copy)]
    struct Unchanged;

    impl From<bool> for Unchanged {
        fn from(_: bool) -> Self {
            unreachable!()
        }
    }

    impl From<Unchanged> for bool {
        fn from(_: Unchanged) -> Self {
            LINES_READ.set(LINES_READ.get() + 1);
            false
        }
    }

    #[test]
    fn settling_many_additions_reads_the_other_side_about_once() {
        let line = |at: usize| Token((at % 1_000) as u32);
        let side = (0..100_000).map(line).collect::<Vec<_>>();
        let mut added = (0..side.len()).map(|at| at % 50 == 25).collect::<Vec<_>>();
        let additions = added.iter().filter(|line| **line).count();
        let mut base = vec![Unchanged; side.len() - additions];

        settle(&side, &[], &mut added, &mut base, 1_000, None).unwrap();

        let read = LINES_READ.get();
        assert!(read <= 2 * side.len(), "{read} for {}", side.len());
    }

    #[test]
    fn whole_files_are_never_compared_when_that_would_search_far_back() {
        const NUM_TOKENS: u32 = 60_010;
        let repeated = |lines: usize| vec![Token(0); lines];
        let distinct = |lines: usize| (10..10 + lines as u32).map(Token).collect::<Vec<_>>();
        let rare = |lines: &[u32]| lines.iter().copied().map(Token).collect::<Vec<_>>();
        let mixed = |lines: usize| {
            (0..lines)
                .map(|line| Token(if line % 3 == 0 { line as u32 + 10 } else { 0 }))
                .collect::<Vec<_>>()
        };
        for (top, removed, added, bottom, slow) in [
            (repeated(60_000), rare(&[]), rare(&[1]), rare(&[]), true),
            (
                rare(&[]),
                rare(&[]),
                distinct(60_000),
                repeated(1_000),
                true,
            ),
            (
                repeated(60_000),
                rare(&[1, 2, 1]),
                rare(&[1, 3, 1, 2, 1]),
                rare(&[]),
                true,
            ),
            (rare(&[1]), mixed(20_000), rare(&[2]), repeated(150), true),
            (
                repeated(1_000),
                rare(&[]),
                rare(&[1]),
                repeated(1_000),
                false,
            ),
            (mixed(2_500), rare(&[1]), rare(&[2]), mixed(100), false),
        ] {
            let base = [&top[..], &removed, &bottom].concat();
            let side = [&top[..], &added, &bottom].concat();
            let steps = look_back_steps(&base, &side, NUM_TOKENS)
                .max(look_back_steps(&side, &base, NUM_TOKENS));
            assert_eq!(steps > MAX_LOOK_BACK_STEPS, slow, "{steps} steps");
            assert_eq!(
                whole_files_are_slow_to_compare(&base, &side, NUM_TOKENS),
                slow
            );
        }
    }
}
