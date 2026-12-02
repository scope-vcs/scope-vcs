use crate::repository::git::RequestPackScope;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnorderedRequestPack {
    pub id: String,
    pub scope: RequestPackScope,
    pub head_oid: String,
    pub prerequisites: Vec<String>,
    pub created_at_unix: i64,
}

pub fn order_request_packs(
    mut packs: Vec<UnorderedRequestPack>,
    revision_heads: &[String],
) -> Vec<String> {
    packs.sort_by(|left, right| {
        (left.created_at_unix, &left.id).cmp(&(right.created_at_unix, &right.id))
    });
    let chain_heads = packs
        .iter()
        .map(|pack| (pack.scope.clone(), pack.head_oid.clone()))
        .collect::<BTreeSet<_>>();
    let mut installed = BTreeSet::new();
    let mut published = BTreeSet::new();
    let mut ordered = Vec::with_capacity(packs.len());
    while !packs.is_empty() {
        let revision = |pack: &UnorderedRequestPack| {
            revision_heads
                .iter()
                .enumerate()
                .find(|(position, head)| {
                    **head == pack.head_oid && !published.contains(&(pack.scope.clone(), *position))
                })
                .map_or(usize::MAX, |(position, _)| position)
        };
        let ready = |pack: &UnorderedRequestPack| {
            pack.prerequisites.iter().all(|prerequisite| {
                let provided = (pack.scope.clone(), prerequisite.clone());
                !chain_heads.contains(&provided) || installed.contains(&provided)
            })
        };
        let rank = |index: &usize| (revision(&packs[*index]), *index);
        let next = (0..packs.len())
            .filter(|index| ready(&packs[*index]))
            .min_by_key(rank)
            .or_else(|| (0..packs.len()).min_by_key(rank))
            .unwrap_or_default();
        let position = revision(&packs[next]);
        let pack = packs.remove(next);
        if position != usize::MAX {
            published.insert((pack.scope.clone(), position));
        }
        installed.insert((pack.scope.clone(), pack.head_oid.clone()));
        ordered.push(pack.id);
    }
    ordered
}
