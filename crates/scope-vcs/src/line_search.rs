use crate::repetitive_diff::{look_back_steps, without_common_ends};
use imara_diff::{Algorithm, Diff, Token};
use std::iter::successors;

const STEPS_PER_REQUEST: u64 = 500_000_000;
const FREE_STEPS_PER_REQUEST: u64 = 100_000_000;
const FREE_STEPS_PER_LINE: u64 = 64;
const STEPS_TO_READ_A_LINE: u64 = 32;
const LINES_PER_STEP_PRICE: u64 = 500_000;
const MAX_REPEATS: u32 = 63;
const MIN_FALLBACK_DEPTH: usize = 256;
const LOOK_BACKS_PER_STEP: usize = 3;
const FALLBACK_TABLES: usize = 4;
const NOWHERE: u32 = u32::MAX;

pub struct MergeWork {
    steps: u64,
    free: u64,
    step_price: u64,
}

impl Default for MergeWork {
    fn default() -> Self {
        Self::new(STEPS_PER_REQUEST, FREE_STEPS_PER_REQUEST)
    }
}

impl MergeWork {
    pub fn new(steps: u64, free: u64) -> Self {
        Self {
            steps,
            free,
            step_price: 1,
        }
    }

    pub(crate) fn read_bytes(&mut self, bytes: u64) -> Option<()> {
        let free = self.free.min(bytes);
        self.steps = self.steps.checked_sub(bytes - free)?;
        self.free -= free;
        Some(())
    }

    pub(crate) fn read_lines(&mut self, lines: usize) -> Option<()> {
        self.read_bytes(STEPS_TO_READ_A_LINE * lines as u64)
    }

    pub(crate) fn for_file<T>(&mut self, lines: usize, merge: impl FnOnce(&mut Self) -> T) -> T {
        let free = self.free.min(FREE_STEPS_PER_LINE * lines as u64);
        let mut file = Self::new(self.steps + free, 0);
        file.step_price = 1 + lines as u64 / LINES_PER_STEP_PRICE;
        let merged = merge(&mut file);
        self.free -= free - file.steps.saturating_sub(self.steps);
        self.steps = self.steps.min(file.steps);
        merged
    }

    pub(crate) fn compare_replacement(
        &mut self,
        old: &[Token],
        new: &[Token],
        num_tokens: u32,
        removed: &mut [bool],
        added: &mut [impl From<bool>],
    ) -> Option<()> {
        self.spend(fallback_steps(old, new, num_tokens))?;
        let mut diff = Diff::default();
        diff.compute_with(Algorithm::Myers, old, new, num_tokens);
        for (line, removed) in removed.iter_mut().enumerate() {
            *removed = diff.is_removed(line as u32);
        }
        for (line, added) in added.iter_mut().enumerate() {
            *added = diff.is_added(line as u32).into();
        }
        Some(())
    }

    fn spend(&mut self, steps: usize) -> Option<()> {
        self.steps = self.steps.checked_sub(steps as u64 * self.step_price)?;
        Some(())
    }
}

pub(crate) fn changed_lines(
    before: &[Token],
    after: &[Token],
    num_tokens: u32,
    work: &mut MergeWork,
) -> Option<(Vec<bool>, Vec<bool>)> {
    let (mut removed, mut added) = (vec![false; before.len()], vec![false; after.len()]);
    let mut index = LineIndex {
        first: vec![NOWHERE; num_tokens as usize],
        repeats: vec![0; num_tokens as usize],
        next: vec![NOWHERE; before.len()],
    };
    let (start, old, new) = without_common_ends(before, after);
    let mut unmatched = vec![(start..start + old.len(), start..start + new.len())];
    while let Some((old_range, new_range)) = unmatched.pop() {
        let (old, new) = (&before[old_range.clone()], &after[new_range.clone()]);
        match index.search(old, new, work)? {
            Shared::Nothing => {
                removed[old_range].fill(true);
                added[new_range].fill(true);
            }
            Shared::Block(block) => {
                let old_start = old_range.start + block.old;
                let new_start = new_range.start + block.new;
                unmatched.push((
                    old_start + block.lines..old_range.end,
                    new_start + block.lines..new_range.end,
                ));
                unmatched.push((old_range.start..old_start, new_range.start..new_start));
            }
            Shared::OnlyFrequentLines => {
                work.compare_replacement(
                    old,
                    new,
                    num_tokens,
                    &mut removed[old_range],
                    &mut added[new_range],
                )?;
            }
        }
    }
    Some((removed, added))
}

fn fallback_steps(old: &[Token], new: &[Token], num_tokens: u32) -> usize {
    let lines = old.len() + new.len();
    let looked_back = look_back_steps(old, new, num_tokens) + look_back_steps(new, old, num_tokens);
    FALLBACK_TABLES * num_tokens as usize
        + lines * lines.min(lines.isqrt().max(MIN_FALLBACK_DEPTH))
        + looked_back / LOOK_BACKS_PER_STEP
}

enum Shared {
    Nothing,
    Block(Block),
    OnlyFrequentLines,
}

#[derive(Default)]
struct Block {
    old: usize,
    new: usize,
    lines: usize,
}

struct LineIndex {
    first: Vec<u32>,
    repeats: Vec<u32>,
    next: Vec<u32>,
}

impl LineIndex {
    fn repeats(&self, line: Token) -> u32 {
        self.repeats[line.0 as usize].min(MAX_REPEATS + 1)
    }

    fn places(&self, line: Token) -> impl Iterator<Item = usize> {
        let known = |place: u32| (place != NOWHERE).then_some(place);
        successors(known(self.first[line.0 as usize]), move |place| {
            known(self.next[*place as usize])
        })
        .take(MAX_REPEATS as usize + 1)
        .map(|place| place as usize)
    }

    fn search(&mut self, old: &[Token], new: &[Token], work: &mut MergeWork) -> Option<Shared> {
        work.spend(old.len() + new.len())?;
        for (place, line) in old.iter().enumerate().rev() {
            self.next[place] = self.first[line.0 as usize];
            self.first[line.0 as usize] = place as u32;
            self.repeats[line.0 as usize] += 1;
        }
        let shared = self.rarest_block(old, new, work);
        for line in old {
            self.first[line.0 as usize] = NOWHERE;
            self.repeats[line.0 as usize] = 0;
        }
        shared
    }

    fn rarest_block(&self, old: &[Token], new: &[Token], work: &mut MergeWork) -> Option<Shared> {
        let same = |(old, new): &(&Token, &Token)| old == new;
        let (mut best, mut fewest, mut shares_lines) = (Block::default(), MAX_REPEATS + 1, false);
        let mut at = 0;
        while let Some(line) = new.get(at) {
            let start = at;
            at += 1;
            let repeats = self.repeats(*line);
            shares_lines |= repeats > 0;
            if repeats > fewest {
                continue;
            }
            let mut next_old = 0;
            for place in self.places(*line) {
                work.spend(1)?;
                if place < next_old {
                    continue;
                }
                let above = old[..place].iter().rev().zip(new[..start].iter().rev());
                let above = above.take_while(same).count();
                let below = old[place..].iter().zip(&new[start..]);
                let below = below.take_while(same).count();
                let lines = above + below;
                work.spend(lines)?;
                let block = &old[place - above..place + below];
                let repeats = block.iter().map(|line| self.repeats(*line)).min()?;
                if best.lines < lines || fewest > repeats {
                    fewest = repeats;
                    best = Block {
                        old: place - above,
                        new: start - above,
                        lines,
                    };
                }
                next_old = place + below;
                at = at.max(start + below);
            }
        }
        Some(if !shares_lines {
            Shared::Nothing
        } else if fewest > MAX_REPEATS {
            Shared::OnlyFrequentLines
        } else {
            Shared::Block(best)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps_spent(before: &[Token], after: &[Token], num_tokens: u32) -> u64 {
        let mut work = MergeWork::new(u64::MAX, 0);
        changed_lines(before, after, num_tokens, &mut work).unwrap();
        u64::MAX - work.steps
    }

    #[test]
    fn the_files_of_a_request_share_its_free_steps() {
        let mut work = MergeWork::new(0, 100);
        let mut file_spends = |steps| work.for_file(1, |file| file.spend(steps)).is_some();
        assert!(!file_spends(65));
        assert!(file_spends(60));
        assert!(!file_spends(41));
        assert!(file_spends(40));
        let whole = MergeWork::default();
        assert!((500_000_000..=600_000_000).contains(&(whole.steps + whole.free)));
        for (lines, price) in [(499_999, 1), (500_000, 2), (1_000_000, 3)] {
            let mut work = MergeWork::new(1_000, 0);
            assert!(work.for_file(lines, |file| file.spend(100)).is_some());
            assert_eq!(work.steps, 1_000 - 100 * price);
        }
    }

    #[test]
    fn both_sides_keep_the_same_lines_in_order() {
        let mut seed = 1_u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % below
        };
        for round in 0..3_000 {
            let kinds = [2, 5, 40, 400][round % 4];
            let before = (0..random(300))
                .map(|_| Token(random(kinds)))
                .collect::<Vec<_>>();
            let mut after = before.clone();
            for _ in 0..random(12) {
                let from = random(after.len() as u32 + 1) as usize;
                let to = after.len().min(from + random(20) as usize);
                let lines = random(20);
                after.splice(from..to, (0..lines).map(|_| Token(random(kinds))));
            }
            let (removed, added) =
                changed_lines(&before, &after, kinds, &mut MergeWork::default()).unwrap();
            let kept = |lines: Vec<Token>, changes: Vec<bool>| {
                assert_eq!(lines.len(), changes.len());
                lines
                    .into_iter()
                    .zip(changes)
                    .filter_map(|(line, changed)| (!changed).then_some(line))
            };
            assert!(
                kept(before, removed).eq(kept(after, added)),
                "round {round}"
            );
        }
    }

    #[test]
    fn frequent_lines_match_the_library_at_the_fallback_boundary() {
        let places = [&[2; 1][..], &[0; 4], &[1], &[0; 60], &[1, 3, 3, 3]].concat();
        let before = places.into_iter().map(Token).collect::<Vec<_>>();
        let after = [0, 1, 3, 4].map(Token);
        let mut diff = Diff::default();
        diff.compute_with(Algorithm::Histogram, &before, &after, 5);
        let (removed, added) =
            changed_lines(&before, &after, 5, &mut MergeWork::default()).unwrap();
        assert!(
            removed
                .into_iter()
                .eq((0..before.len() as u32).map(|i| diff.is_removed(i)))
        );
        assert!(
            added
                .into_iter()
                .eq((0..after.len() as u32).map(|i| diff.is_added(i)))
        );
    }

    #[test]
    fn every_kind_of_searching_is_counted() {
        let distinct = |from: u32| (from..from + 50).map(Token).collect::<Vec<_>>();
        assert_eq!(steps_spent(&distinct(0), &distinct(50), 100), 100);

        let one_line_in_fifty_places = distinct(1)
            .into_iter()
            .flat_map(|line| [line, Token(0)])
            .collect::<Vec<_>>();
        let once = [Token(60), Token(0), Token(61)];
        assert!(steps_spent(&one_line_in_fifty_places, &once, 62) >= 103 + 2 * 50 + 101);

        let frequent = |lines: usize, every: usize| {
            (0..lines)
                .map(|line| Token(u32::from(line % every == 0)))
                .collect::<Vec<_>>()
        };
        let (before, after) = (
            [frequent(200, 2), vec![Token(2)]].concat(),
            frequent(300, 3),
        );
        assert!(steps_spent(&before, &after, 3) >= 501 * 256);
        let looked_back = look_back_steps(&before, &after, 3) + look_back_steps(&after, &before, 3);
        let steps = fallback_steps(&before, &after, 3);
        assert!(steps >= 501 * 256 + looked_back / LOOK_BACKS_PER_STEP);
        assert_eq!(
            fallback_steps(&before, &after, 1_003),
            steps + 1_000 * FALLBACK_TABLES
        );
    }
}
