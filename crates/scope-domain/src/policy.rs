use crate::{
    repo_control::{is_private_control_path, is_repo_rules_path},
    views::{ViewId, Views, ZoneId},
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Borrow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScopePathError {
    #[error("path must be absolute and start with /")]
    RelativePath,
    #[error("path cannot contain empty segments, . or ..")]
    InvalidSegment,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PolicyError {
    #[error("rule at {child} is visible to views that cannot read its parent {parent}")]
    VisibilityIsland { child: ScopePath, parent: ScopePath },
}

pub fn without_hfs_ignored_characters(component: &str) -> String {
    component
        .chars()
        .filter(|character| {
            !matches!(
                character,
                '\u{200c}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{206a}'..='\u{206f}'
                    | '\u{feff}'
            )
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ScopePath(String);

impl ScopePath {
    pub fn parse(input: impl AsRef<str>) -> Result<Self, ScopePathError> {
        let raw = input.as_ref();
        if !raw.starts_with('/') {
            return Err(ScopePathError::RelativePath);
        }

        let mut parts = Vec::new();
        for part in raw.split('/') {
            if part.is_empty() {
                continue;
            }
            if part == "." || part == ".." {
                return Err(ScopePathError::InvalidSegment);
            }
            parts.push(part);
        }

        if parts.is_empty() {
            Ok(Self("/".to_string()))
        } else {
            Ok(Self(format!("/{}", parts.join("/"))))
        }
    }

    pub(crate) fn is_canonical(path: &str) -> bool {
        path == "/"
            || path
                .strip_prefix('/')
                .is_some_and(|rest| !rest.split('/').any(|part| matches!(part, "" | "." | "..")))
    }

    pub fn root() -> Self {
        Self("/".to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn folders(&self) -> impl Iterator<Item = Self> {
        self.0
            .match_indices('/')
            .filter(|(end, _)| *end > 0)
            .map(|(end, _)| Self(self.0[..end].to_string()))
    }

    fn self_and_ancestors(&self) -> impl Iterator<Item = &str> {
        let path = self.0.as_str();
        let parents = path.rmatch_indices('/').map(move |(separator, _)| {
            if separator == 0 {
                "/"
            } else {
                &path[..separator]
            }
        });
        std::iter::once(path).chain(parents.filter(move |parent| *parent != path))
    }
}

impl Borrow<str> for ScopePath {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ScopePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelRule {
    pub path: ScopePath,
    pub zone: ZoneId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    default: ZoneId,
    #[serde(deserialize_with = "deserialize_rules")]
    rules: Vec<LabelRule>,
}

fn deserialize_rules<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<LabelRule>, D::Error> {
    Ok(rules_by_path(Vec::<LabelRule>::deserialize(deserializer)?))
}

fn rules_by_path(rules: impl IntoIterator<Item = LabelRule>) -> Vec<LabelRule> {
    rules
        .into_iter()
        .map(|rule| (rule.path, rule.zone))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .map(|(path, zone)| LabelRule { path, zone })
        .collect()
}

impl Policy {
    pub fn new(default: ZoneId) -> Self {
        Self {
            default,
            rules: Vec::new(),
        }
    }

    pub fn add_rule(&mut self, rule: LabelRule, views: &Views) -> Result<(), PolicyError> {
        self.add_rules([rule], views)
    }

    pub fn add_rules(
        &mut self,
        rules: impl IntoIterator<Item = LabelRule>,
        views: &Views,
    ) -> Result<(), PolicyError> {
        let mut additions = rules.into_iter().peekable();
        if additions.peek().is_none() {
            return Ok(());
        }
        let rules = self
            .rules
            .iter()
            .cloned()
            .chain(additions)
            .map(|rule| (rule.path, rule.zone))
            .collect::<BTreeMap<_, _>>();
        for (path, zone) in &rules {
            let readers = views.zone_reader_mask(zone);
            for (separator, _) in path.as_str().match_indices('/') {
                let ancestor = if separator == 0 {
                    "/"
                } else {
                    &path.as_str()[..separator]
                };
                if ancestor != path.as_str()
                    && rules
                        .get(ancestor)
                        .is_some_and(|parent| readers & !views.zone_reader_mask(parent) != 0)
                {
                    return Err(PolicyError::VisibilityIsland {
                        child: path.clone(),
                        parent: ScopePath(ancestor.to_string()),
                    });
                }
            }
        }
        self.rules = rules
            .into_iter()
            .map(|(path, zone)| LabelRule { path, zone })
            .collect();
        Ok(())
    }

    fn rule_at(&self, path: &str) -> Option<&LabelRule> {
        self.rules
            .binary_search_by(|rule| rule.path.as_str().cmp(path))
            .ok()
            .map(|index| &self.rules[index])
    }

    fn effective_rule(&self, path: &ScopePath) -> Option<&LabelRule> {
        path.self_and_ancestors()
            .find_map(|ancestor| self.rule_at(ancestor))
    }

    pub fn label(&self, path: &ScopePath, views: &Views) -> ZoneId {
        if is_repo_rules_path(path) {
            return views.rules_zone().clone();
        }
        if is_private_control_path(path) {
            return views.full_only_zone().clone();
        }
        self.effective_rule(path)
            .map(|rule| rule.zone.clone())
            .unwrap_or_else(|| self.default.clone())
    }

    pub fn for_request_paths(
        &self,
        config: &crate::repo_config::RepoConfig,
        history: &crate::requests::PathHistory,
        reader: &ViewId,
        paths: &[ScopePath],
    ) -> Self {
        let mut historical_labels = BTreeMap::<&ScopePath, BTreeSet<&ZoneId>>::new();
        for (path, label) in &history.file_change_labels {
            historical_labels.entry(path).or_default().insert(label);
        }
        for (path, old_label, new_label) in &history.visibility_changes {
            historical_labels
                .entry(path)
                .or_default()
                .extend([old_label, new_label]);
        }
        let rules = paths.iter().map(|path| {
            #[expect(clippy::expect_used)]
            let zone = if history.live_paths.contains(path) || self.rule_at(path.as_str()).is_some()
            {
                self.label(path, config.views())
            } else if let Some(labels) = historical_labels.get(path) {
                (**labels
                    .iter()
                    .find(|label| !config.views().shows(reader, path, label))
                    .or_else(|| labels.first())
                    .expect("historical label sets are created with at least one label"))
                .clone()
            } else {
                config.label_for_path(path)
            };
            LabelRule {
                path: path.clone(),
                zone,
            }
        });
        Self {
            default: config.views().full_only_zone().clone(),
            rules: rules_by_path(rules),
        }
    }

    pub fn remove_rule(&mut self, path: &ScopePath) {
        self.rules.retain(|rule| &rule.path != path);
    }

    pub fn can_read(&self, path: &ScopePath, reader: &ViewId, views: &Views) -> bool {
        views.shows(reader, path, &self.label(path, views))
    }

    pub fn rules(&self) -> &[LabelRule] {
        &self.rules
    }

    pub fn split_rules(self, at: impl Fn(&ScopePath) -> bool) -> (Self, Vec<LabelRule>) {
        let (split, rules) = self.rules.into_iter().partition(|rule| at(&rule.path));
        (
            Self {
                default: self.default,
                rules,
            },
            split,
        )
    }

    pub fn join_rules(self, rules: impl IntoIterator<Item = LabelRule>) -> Self {
        Self {
            default: self.default,
            rules: rules_by_path(self.rules.into_iter().chain(rules)),
        }
    }
}
