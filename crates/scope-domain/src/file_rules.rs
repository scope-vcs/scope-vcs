use super::{
    policy::ScopePath,
    repo_config::{RepoConfigFileRule, caseless_normalized, pattern_base_path},
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    fmt,
    ops::{Deref, DerefMut},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileRules {
    rules: Vec<RepoConfigFileRule>,
    #[serde(skip)]
    index: OnceLock<Arc<[IndexedRule]>>,
}

struct IndexedRule {
    position: usize,
    respelled_base: Option<String>,
    answers: Lookup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lookup {
    MatchingAndBelow,
    Matching,
    Below,
}

#[derive(Clone, Copy)]
pub(crate) struct MatchingRule<'a> {
    pub(crate) rule: &'a RepoConfigFileRule,
    pub(crate) specificity: usize,
}

impl FileRules {
    pub(crate) fn matching(
        &self,
        caseless_path: &str,
        skipped_rule: Option<usize>,
    ) -> Vec<MatchingRule<'_>> {
        let mut rest = self.index();
        let mut matches = Vec::new();
        let ends = caseless_path
            .match_indices('/')
            .map(|(separator, _)| separator)
            .chain([caseless_path.len()]);
        for end in ends {
            let base = &caseless_path[..end];
            rest = &rest[rest.partition_point(|entry| self.caseless_base(entry) < base)..];
            if !rest
                .first()
                .is_some_and(|entry| self.caseless_base(entry).starts_with(base))
            {
                break;
            }
            let at_base = &rest[..rest.partition_point(|entry| self.caseless_base(entry) == base)];
            matches.extend(
                self.active(at_base, Lookup::Matching, skipped_rule)
                    .filter(|(_, rule)| end == caseless_path.len() || rule.path.ends_with("/**"))
                    .map(|(position, rule)| {
                        (
                            position,
                            MatchingRule {
                                rule,
                                specificity: end,
                            },
                        )
                    }),
            );
        }
        matches.sort_unstable_by_key(|(position, _)| *position);
        matches.into_iter().map(|(_, matching)| matching).collect()
    }

    pub(crate) fn below(&self, caseless_path: &str) -> impl Iterator<Item = &RepoConfigFileRule> {
        let folder = format!("{caseless_path}/");
        let index = self.index();
        let start = index.partition_point(|entry| self.caseless_base(entry) < folder.as_str());
        let end = start
            + index[start..]
                .partition_point(|entry| self.caseless_base(entry).starts_with(&folder));
        self.active(&index[start..end], Lookup::Below, None)
            .map(|(_, rule)| rule)
    }

    fn active<'a>(
        &'a self,
        entries: &'a [IndexedRule],
        lookup: Lookup,
        skipped_rule: Option<usize>,
    ) -> impl Iterator<Item = (usize, &'a RepoConfigFileRule)> {
        entries
            .chunk_by(|left, right| {
                self.rules[left.position].path == self.rules[right.position].path
            })
            .filter_map(move |same_pattern| {
                same_pattern
                    .iter()
                    .rev()
                    .filter(|entry| [Lookup::MatchingAndBelow, lookup].contains(&entry.answers))
                    .map(|entry| entry.position)
                    .find(|position| skipped_rule != Some(*position))
            })
            .map(|position| (position, &self.rules[position]))
    }

    fn index(&self) -> &[IndexedRule] {
        self.index.get_or_init(|| {
            let mut index = Vec::with_capacity(self.rules.len());
            for (position, rule) in self.rules.iter().enumerate() {
                let base = pattern_base_path(&rule.path);
                let canonical = ScopePath::is_canonical(base);
                index.push(IndexedRule {
                    position,
                    respelled_base: match caseless_normalized(base) {
                        Cow::Borrowed(_) => None,
                        Cow::Owned(respelled) => Some(respelled),
                    },
                    answers: if canonical {
                        Lookup::MatchingAndBelow
                    } else {
                        Lookup::Matching
                    },
                });
                if !canonical && let Ok(parsed) = ScopePath::parse(base) {
                    index.push(IndexedRule {
                        position,
                        respelled_base: Some(caseless_normalized(parsed.as_str()).into_owned()),
                        answers: Lookup::Below,
                    });
                }
            }
            index.sort_by(|left, right| {
                let key = |entry| (self.caseless_base(entry), &self.rules[entry.position].path);
                key(left).cmp(&key(right))
            });
            index.into()
        })
    }

    fn caseless_base<'a>(&'a self, entry: &'a IndexedRule) -> &'a str {
        entry
            .respelled_base
            .as_deref()
            .unwrap_or_else(|| pattern_base_path(&self.rules[entry.position].path))
    }
}

impl Deref for FileRules {
    type Target = Vec<RepoConfigFileRule>;

    fn deref(&self) -> &Self::Target {
        &self.rules
    }
}

impl DerefMut for FileRules {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.index.take();
        &mut self.rules
    }
}

impl From<Vec<RepoConfigFileRule>> for FileRules {
    fn from(rules: Vec<RepoConfigFileRule>) -> Self {
        Self {
            rules,
            index: OnceLock::new(),
        }
    }
}

impl FromIterator<RepoConfigFileRule> for FileRules {
    fn from_iter<I: IntoIterator<Item = RepoConfigFileRule>>(rules: I) -> Self {
        Vec::from_iter(rules).into()
    }
}

impl IntoIterator for FileRules {
    type Item = RepoConfigFileRule;
    type IntoIter = std::vec::IntoIter<RepoConfigFileRule>;

    fn into_iter(self) -> Self::IntoIter {
        self.rules.into_iter()
    }
}

impl<'a> IntoIterator for &'a FileRules {
    type Item = &'a RepoConfigFileRule;
    type IntoIter = std::slice::Iter<'a, RepoConfigFileRule>;

    fn into_iter(self) -> Self::IntoIter {
        self.rules.iter()
    }
}

impl PartialEq for FileRules {
    fn eq(&self, other: &Self) -> bool {
        self.rules == other.rules
    }
}

impl Eq for FileRules {}

impl fmt::Debug for FileRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.rules.fmt(f)
    }
}

#[cfg(test)]
#[path = "file_rules_tests.rs"]
mod tests;
