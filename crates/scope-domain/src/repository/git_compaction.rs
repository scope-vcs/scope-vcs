mod request_order;

use super::git::{
    GitPoolPack, GitPoolPackOwner, GitPoolPackStorage, GitSegmentRef, RequestPackScope,
};
pub use request_order::{UnorderedRequestPack, order_request_packs};
use std::{collections::BTreeSet, ops::Range};

pub const GIT_COMPACTION_BUCKET_BYTES: u64 = 128 * 1024 * 1024;
pub const REQUEST_PACK_CHAIN_LIMIT: usize = 8;

pub fn request_pack_chain_needs_compaction(stored_packs: usize) -> bool {
    stored_packs > REQUEST_PACK_CHAIN_LIMIT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CompactionBucket {
    bytes: u64,
}

impl CompactionBucket {
    fn new(max_source_bytes: u64) -> Self {
        Self {
            bytes: max_source_bytes.min(GIT_COMPACTION_BUCKET_BYTES),
        }
    }

    fn is_frozen(self, pack: &GitPoolPack) -> bool {
        pack.storage.stored_bytes() >= self.bytes.div_ceil(2)
    }

    fn rewrite_floor(self) -> u64 {
        self.bytes / 128
    }

    fn fits(self, total: u64) -> bool {
        total <= self.bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GitCompactionChain {
    Main,
    Request {
        request_id: String,
        scope: RequestPackScope,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCompactionPlan {
    selected_packs: Vec<GitPoolPack>,
    owner: GitPoolPackOwner,
    head_oid: String,
    prerequisites: Vec<String>,
}

impl GitCompactionPlan {
    pub fn select_main(
        packs: &[GitPoolPack],
        max_source_bytes: u64,
    ) -> Result<Option<Self>, GitCompactionError> {
        validate_main_chain(packs)?;
        let bucket = CompactionBucket::new(max_source_bytes);
        let Some(selected) = main_selection(packs, bucket) else {
            return Ok(None);
        };
        let selected = packs[selected].to_vec();
        let (first, last) = (&selected[0], &selected[selected.len() - 1]);
        Ok(Some(Self {
            owner: GitPoolPackOwner::Main {
                first_sequence: main_range(first)?.first,
                last_sequence: main_range(last)?.last,
            },
            head_oid: last.head_oid.clone(),
            prerequisites: first.prerequisites.clone(),
            selected_packs: selected,
        }))
    }

    pub fn select_request(
        packs: &[GitPoolPack],
        max_source_bytes: u64,
    ) -> Result<Option<Self>, GitCompactionError> {
        let (request_id, scope) = validate_request_chain(packs)?;
        if !request_pack_chain_needs_compaction(packs.len()) {
            return Ok(None);
        }
        let bucket = CompactionBucket::new(max_source_bytes);
        let Some(window) = request_windows(packs, bucket)
            .into_iter()
            .filter_map(|window| installable_prefix(packs, window.range))
            .max_by_key(|window| (window.range.len(), std::cmp::Reverse(window.range.start)))
        else {
            return Ok(None);
        };
        let selected = packs[window.range].to_vec();
        let head_oid = selected[selected.len() - 1].head_oid.clone();
        let earlier_heads = window
            .covered
            .into_iter()
            .filter(|head| head != &head_oid)
            .collect();
        Ok(Some(Self {
            owner: GitPoolPackOwner::Request {
                request_id,
                scope,
                earlier_heads,
            },
            head_oid,
            prerequisites: window.external.into_iter().collect(),
            selected_packs: selected,
        }))
    }

    pub fn selected_packs(&self) -> &[GitPoolPack] {
        &self.selected_packs
    }

    pub fn owner(&self) -> &GitPoolPackOwner {
        &self.owner
    }

    pub fn chain(&self) -> GitCompactionChain {
        match &self.owner {
            GitPoolPackOwner::Main { .. } => GitCompactionChain::Main,
            GitPoolPackOwner::Request {
                request_id, scope, ..
            } => GitCompactionChain::Request {
                request_id: request_id.clone(),
                scope: scope.clone(),
            },
        }
    }

    pub fn replacement(&self, segment: GitSegmentRef) -> Result<GitPoolPack, GitCompactionError> {
        let replacement = GitPoolPack {
            id: segment.segment_id.clone(),
            owner: self.owner.clone(),
            head_oid: self.head_oid.clone(),
            prerequisites: self.prerequisites.clone(),
            storage: GitPoolPackStorage::Segment(segment),
        };
        self.validate_replacement(&replacement)?;
        Ok(replacement)
    }

    pub fn validate_replacement(
        &self,
        replacement: &GitPoolPack,
    ) -> Result<(), GitCompactionError> {
        if replacement.owner != self.owner
            || replacement.head_oid != self.head_oid
            || replacement.prerequisites != self.prerequisites
            || replacement
                .storage
                .segment()
                .map(|segment| &segment.segment_id)
                != Some(&replacement.id)
        {
            return Err(GitCompactionError::ReplacementBoundaryMismatch);
        }
        Ok(())
    }
}

fn main_selection(packs: &[GitPoolPack], bucket: CompactionBucket) -> Option<Range<usize>> {
    let mut start = 0;
    while start < packs.len() {
        if bucket.is_frozen(&packs[start]) {
            start += 1;
            continue;
        }
        let end = (start..packs.len())
            .find(|index| bucket.is_frozen(&packs[*index]))
            .unwrap_or(packs.len());
        let selected = if end == packs.len() {
            geometric_window(&packs[start..end], bucket)
        } else {
            sealed_window(&packs[start..end], bucket)
        };
        if let Some(selected) = selected {
            return Some(start + selected.start..start + selected.end);
        }
        start = end;
    }
    None
}

fn sealed_window(run: &[GitPoolPack], bucket: CompactionBucket) -> Option<Range<usize>> {
    (0..run.len().saturating_sub(1)).find_map(|start| bucket_window(run, start, bucket))
}

fn geometric_window(run: &[GitPoolPack], bucket: CompactionBucket) -> Option<Range<usize>> {
    let mut newer = run
        .iter()
        .map(|pack| pack.storage.stored_bytes())
        .rev()
        .scan(0_u64, |total, bytes| {
            let newer = *total;
            *total = total.saturating_add(bytes);
            Some(newer)
        })
        .collect::<Vec<_>>();
    newer.reverse();
    (0..run.len().saturating_sub(1))
        .find(|index| {
            run[*index].storage.stored_bytes()
                < newer[*index].saturating_mul(2).max(bucket.rewrite_floor())
        })
        .and_then(|start| bucket_window(run, start, bucket))
}

fn bucket_window(
    run: &[GitPoolPack],
    start: usize,
    bucket: CompactionBucket,
) -> Option<Range<usize>> {
    let mut total = 0_u64;
    let end = start
        + run[start..]
            .iter()
            .take_while(|pack| {
                total
                    .checked_add(pack.storage.stored_bytes())
                    .filter(|extended| bucket.fits(*extended))
                    .map(|extended| total = extended)
                    .is_some()
            })
            .count();
    (end - start >= 2).then_some(start..end)
}

struct RequestWindow {
    range: Range<usize>,
    covered: BTreeSet<String>,
    external: BTreeSet<String>,
}

fn request_windows(packs: &[GitPoolPack], bucket: CompactionBucket) -> Vec<RequestWindow> {
    let mut windows = Vec::new();
    let mut start = 0;
    while start < packs.len() {
        if bucket.is_frozen(&packs[start]) {
            start += 1;
            continue;
        }
        let mut window = RequestWindow {
            range: start..start,
            covered: BTreeSet::new(),
            external: BTreeSet::new(),
        };
        let mut total = 0_u64;
        for (index, pack) in packs.iter().enumerate().skip(start) {
            let linked = index == start
                || pack
                    .prerequisites
                    .iter()
                    .any(|prerequisite| prerequisite == &packs[index - 1].head_oid);
            let Some(extended) = total
                .checked_add(pack.storage.stored_bytes())
                .filter(|extended| bucket.fits(*extended))
            else {
                break;
            };
            if bucket.is_frozen(pack) || !linked || !window.absorb(pack) {
                break;
            }
            total = extended;
            window.range.end = index + 1;
        }
        start = window.range.end.max(start + 1);
        windows.push(window);
    }
    windows
}

fn installable_prefix(packs: &[GitPoolPack], range: Range<usize>) -> Option<RequestWindow> {
    (range.start + 2..=range.end)
        .rev()
        .map(|end| absorbed_window(packs, range.start..end))
        .find(|window| window.installs_beside_the_rest_of(packs))
}

fn absorbed_window(packs: &[GitPoolPack], range: Range<usize>) -> RequestWindow {
    let mut window = RequestWindow {
        range: range.clone(),
        covered: BTreeSet::new(),
        external: BTreeSet::new(),
    };
    for pack in &packs[range] {
        window.absorb(pack);
    }
    window
}

impl RequestWindow {
    fn installs_beside_the_rest_of(&self, packs: &[GitPoolPack]) -> bool {
        let chain_heads = packs
            .iter()
            .flat_map(GitPoolPack::provided_heads)
            .collect::<BTreeSet<_>>();
        let mut installed = BTreeSet::new();
        let satisfied = |prerequisite: &String, installed: &BTreeSet<&str>| {
            !chain_heads.contains(prerequisite.as_str())
                || installed.contains(prerequisite.as_str())
        };
        let mut remaining = packs
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.range.contains(index))
            .map(|(_, pack)| pack)
            .collect::<Vec<_>>();
        loop {
            let (ready, waiting) = remaining.into_iter().partition::<Vec<_>, _>(|pack| {
                pack.prerequisites
                    .iter()
                    .all(|prerequisite| satisfied(prerequisite, &installed))
            });
            remaining = waiting;
            if ready.is_empty() {
                break;
            }
            installed.extend(ready.into_iter().flat_map(GitPoolPack::provided_heads));
        }
        self.external
            .iter()
            .all(|prerequisite| satisfied(prerequisite, &installed))
    }

    fn absorb(&mut self, pack: &GitPoolPack) -> bool {
        let external = pack
            .prerequisites
            .iter()
            .filter(|prerequisite| !self.covered.contains(*prerequisite))
            .cloned()
            .collect::<BTreeSet<_>>();
        let provided = pack
            .provided_heads()
            .map(str::to_string)
            .collect::<Vec<_>>();
        if provided
            .iter()
            .any(|head| self.external.contains(head) || external.contains(head))
        {
            return false;
        }
        self.external.extend(external);
        self.covered.extend(provided);
        true
    }
}

#[derive(Clone, Copy)]
struct MainRange {
    first: u64,
    last: u64,
}

fn main_range(pack: &GitPoolPack) -> Result<MainRange, GitCompactionError> {
    let (first, last) =
        pack.owner
            .main_sequences()
            .ok_or_else(|| GitCompactionError::NotMainPack {
                pack_id: pack.id.clone(),
            })?;
    if first == 0 || first > last {
        return Err(GitCompactionError::InvalidRange {
            first_sequence: first,
            last_sequence: last,
        });
    }
    Ok(MainRange { first, last })
}

fn validate_main_chain(packs: &[GitPoolPack]) -> Result<(), GitCompactionError> {
    let mut previous: Option<(&GitPoolPack, MainRange)> = None;
    for pack in packs {
        let range = main_range(pack)?;
        match previous {
            Some((previous_pack, previous_range)) => {
                validate_link(previous_pack, &previous_range, pack, &range)?
            }
            None if range.first != 1 || !pack.prerequisites.is_empty() => {
                return Err(GitCompactionError::InvalidStart {
                    first_sequence: range.first,
                });
            }
            None => {}
        }
        previous = Some((pack, range));
    }
    Ok(())
}

fn validate_link(
    previous: &GitPoolPack,
    previous_range: &MainRange,
    next: &GitPoolPack,
    next_range: &MainRange,
) -> Result<(), GitCompactionError> {
    if previous_range.last.checked_add(1) != Some(next_range.first) {
        return Err(GitCompactionError::NonContiguous {
            previous_last_sequence: previous_range.last,
            next_first_sequence: next_range.first,
        });
    }
    if next.prerequisites != [previous.head_oid.clone()] {
        return Err(GitCompactionError::DisconnectedHistory {
            previous_head_oid: previous.head_oid.clone(),
            next_prerequisites: next.prerequisites.clone(),
        });
    }
    Ok(())
}

fn validate_request_chain(
    packs: &[GitPoolPack],
) -> Result<(String, super::git::RequestPackScope), GitCompactionError> {
    let mut chain = None;
    for pack in packs {
        let GitPoolPackOwner::Request {
            request_id, scope, ..
        } = &pack.owner
        else {
            return Err(GitCompactionError::NotRequestPack {
                pack_id: pack.id.clone(),
            });
        };
        match &chain {
            None => chain = Some((request_id.clone(), scope.clone())),
            Some((chain_request, chain_scope))
                if chain_request == request_id && chain_scope == scope => {}
            Some(_) => {
                return Err(GitCompactionError::MixedRequestChain {
                    pack_id: pack.id.clone(),
                });
            }
        }
    }
    chain.ok_or(GitCompactionError::EmptyRequestChain)
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GitCompactionError {
    #[error("Git pool pack {pack_id} is not a main pack")]
    NotMainPack { pack_id: String },
    #[error("Git main pack range {first_sequence}..{last_sequence} is invalid")]
    InvalidRange {
        first_sequence: u64,
        last_sequence: u64,
    },
    #[error(
        "Git main packs must start at sequence 1 without prerequisites, found {first_sequence}"
    )]
    InvalidStart { first_sequence: u64 },
    #[error(
        "Git main packs have a gap or overlap between sequences {previous_last_sequence} and {next_first_sequence}"
    )]
    NonContiguous {
        previous_last_sequence: u64,
        next_first_sequence: u64,
    },
    #[error(
        "Git main pack history is disconnected: previous head {previous_head_oid}, next prerequisites {next_prerequisites:?}"
    )]
    DisconnectedHistory {
        previous_head_oid: String,
        next_prerequisites: Vec<String>,
    },
    #[error("Git pool pack {pack_id} is not a request pack")]
    NotRequestPack { pack_id: String },
    #[error("Git request pack {pack_id} belongs to a different request chain")]
    MixedRequestChain { pack_id: String },
    #[error("Git request pack compaction requires at least one pack")]
    EmptyRequestChain,
    #[error("Git compaction replacement must cover exactly the selected packs")]
    ReplacementBoundaryMismatch,
}

#[cfg(test)]
mod tests;
