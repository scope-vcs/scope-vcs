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

#[cfg(test)]
mod tests {
    use super::*;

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
}
