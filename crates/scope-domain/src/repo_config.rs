use super::{
    policy::{ScopePath, ScopePathError},
    repo_control::{is_private_control_path, is_repo_control_pattern, is_repo_rules_path},
    views::{ViewId, Views, ZoneId},
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::HashSet};
use thiserror::Error;
use unicase::UniCase;

pub const REPO_CONFIG_KIND: &str = "scope.repo-config";
pub const REPO_CONFIG_VERSION: u64 = 5;

#[derive(Debug, Error)]
pub enum RepoConfigError {
    #[error("repo config JSON is invalid: {0}")]
    InvalidJson(serde_json::Error),
    #[error("repo config kind must be scope.repo-config")]
    InvalidKind,
    #[error("repo config version must be {REPO_CONFIG_VERSION}")]
    InvalidVersion,
    #[error("repo config path must be absolute and start with /")]
    RelativePath,
    #[error("repo config path cannot contain empty segments, . or ..")]
    InvalidSegment,
    #[error("repo config cannot configure reserved Scope control path {0}")]
    ReservedControlPath(String),
    #[error("repo config contains an unknown zone {0}")]
    UnknownZone(ZoneId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfig {
    pub kind: String,
    pub version: u64,
    #[serde(flatten)]
    pub views: Views,
    pub files: RepoConfigFiles,
    #[serde(default)]
    pub history: RepoConfigHistory,
    #[serde(default, skip_serializing_if = "RepoConfigDependencies::is_empty")]
    pub dependencies: RepoConfigDependencies,
}

impl RepoConfig {
    pub fn object_generation_for_view(&self, view: &ViewId) -> String {
        let mut digest = Sha256::new();
        digest.update([u8::from(self.views.is_full(view))]);
        for zone in self.views.view_zones(view) {
            digest.update(zone.as_str());
            digest.update([0]);
        }
        digest.update([1]);
        let mut readable = self.views.readable_views(Some(view));
        readable.retain(|readable| *readable != view);
        readable.sort();
        for readable in readable {
            digest.update(readable.as_str());
            digest.update([0]);
        }
        digest.update([2]);
        if !self.views.is_full(view) {
            for rewrite in &self.history.rewrites {
                let HistoryRewriteAction::RedactHistory { to } = &rewrite.action;
                digest.update(rewrite.path.as_str());
                digest.update([0]);
                digest.update(to.as_str());
                digest.update([0]);
            }
        }
        hex::encode(&digest.finalize()[..16])
    }

    pub fn with_default_zone(default: ZoneId) -> Self {
        Self {
            kind: REPO_CONFIG_KIND.to_string(),
            version: REPO_CONFIG_VERSION,
            views: Views::builtin(),
            files: RepoConfigFiles {
                default,
                rules: Vec::new(),
            },
            history: RepoConfigHistory::default(),
            dependencies: RepoConfigDependencies::default(),
        }
    }

    pub fn parse_json(bytes: &[u8]) -> Result<Self, RepoConfigError> {
        let config: Self = serde_json::from_slice(bytes).map_err(RepoConfigError::InvalidJson)?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), RepoConfigError> {
        if self.kind != REPO_CONFIG_KIND {
            return Err(RepoConfigError::InvalidKind);
        }
        if self.version != REPO_CONFIG_VERSION {
            return Err(RepoConfigError::InvalidVersion);
        }
        if !self.views.has_zone(&self.files.default) {
            return Err(RepoConfigError::UnknownZone(self.files.default.clone()));
        }
        for rule in &self.files.rules {
            if !self.views.has_zone(&rule.zone) {
                return Err(RepoConfigError::UnknownZone(rule.zone.clone()));
            }
            validate_config_pattern(&rule.path)?;
            if is_repo_control_pattern(&rule.path) {
                return Err(RepoConfigError::ReservedControlPath(rule.path.clone()));
            }
        }
        for rewrite in &self.history.rewrites {
            let HistoryRewriteAction::RedactHistory { to } = &rewrite.action;
            if !self.views.has_zone(to) {
                return Err(RepoConfigError::UnknownZone(to.clone()));
            }
            validate_config_pattern(&rewrite.path)?;
            if is_repo_control_pattern(&rewrite.path) {
                return Err(RepoConfigError::ReservedControlPath(rewrite.path.clone()));
            }
        }
        for root in &self.dependencies.roots {
            validate_config_pattern(root)?;
            if is_repo_control_pattern(root) {
                return Err(RepoConfigError::ReservedControlPath(root.clone()));
            }
        }
        Ok(())
    }

    pub fn configured_root_pattern(&self, rel_path: &str) -> Option<&str> {
        let path = format!("/{rel_path}");
        self.dependencies
            .roots
            .iter()
            .find(|pattern| pattern_matches_path(pattern, &path))
            .map(String::as_str)
    }

    pub fn matches_configured_root(&self, rel_path: &str) -> bool {
        self.configured_root_pattern(rel_path).is_some()
    }

    pub fn views(&self) -> &Views {
        &self.views
    }

    pub fn files(&self) -> &RepoConfigFiles {
        &self.files
    }

    pub fn has_file_rules(&self) -> bool {
        !self.files.rules.is_empty()
    }

    pub fn label_for_path(&self, path: &ScopePath) -> ZoneId {
        self.label_for_path_skipping_rule(path, None)
    }

    pub fn view_shows_path(&self, view: &ViewId, path: &ScopePath) -> bool {
        self.views.shows(view, path, &self.label_for_path(path))
    }

    pub fn view_hides_descendant(&self, view: &ViewId, path: &ScopePath) -> bool {
        if self.views.is_full(view) {
            return false;
        }
        let active_rules = self.active_rules_skipping(None);
        let recursive_rules = active_rules
            .iter()
            .copied()
            .filter(|rule| rule.path.ends_with("/**"))
            .collect::<Vec<_>>();
        let (inherited_zone, _) = self.resolve_rule_label(path.as_str(), &recursive_rules);
        if !self.views.reads_zone(view, &inherited_zone) {
            return true;
        }
        let caseless_path = caseless_normalized(path.as_str());
        let prefix = format!("{caseless_path}/");
        active_rules.iter().any(|rule| {
            !self.views.reads_zone(view, &rule.zone)
                && ScopePath::parse(pattern_base_path(&rule.path))
                    .is_ok_and(|parsed| caseless_normalized(parsed.as_str()).starts_with(&prefix))
        })
    }

    pub fn history_redacted_zone(&self, path: &ScopePath, zone: &ZoneId) -> ZoneId {
        self.history
            .rewrites
            .iter()
            .filter(|rewrite| rewrite.matches_path(path))
            .fold(zone.clone(), |current, rewrite| {
                rewrite
                    .action
                    .redacted_zone(&self.views, &self.views, &current)
            })
    }

    pub(crate) fn label_for_path_skipping_rule(
        &self,
        path: &ScopePath,
        skipped_rule: Option<usize>,
    ) -> ZoneId {
        self.resolve_path_label(path, skipped_rule).0
    }

    pub(crate) fn resolve_path_label<'a>(
        &'a self,
        path: &ScopePath,
        skipped_rule: Option<usize>,
    ) -> (ZoneId, Option<&'a RepoConfigFileRule>) {
        if is_repo_rules_path(path) {
            return (self.views.rules_zone().clone(), None);
        }
        if is_private_control_path(path) {
            return (self.views.full_only_zone().clone(), None);
        }

        let active_rules = self.active_rules_skipping(skipped_rule);
        self.resolve_rule_label(path.as_str(), &active_rules)
    }

    fn resolve_rule_label<'a>(
        &'a self,
        path: &str,
        active_rules: &[&'a RepoConfigFileRule],
    ) -> (ZoneId, Option<&'a RepoConfigFileRule>) {
        let mut exact_match: Option<(usize, &'a RepoConfigFileRule)> = None;
        for rule in active_rules {
            if exact_pattern_matches_path(&rule.path, path) {
                let specificity = caseless_normalized(pattern_base_path(&rule.path)).len();
                if exact_match.is_none_or(|(best, _)| specificity >= best) {
                    exact_match = Some((specificity, *rule));
                }
            }
        }

        let exact_specificity = exact_match.map_or(0, |(specificity, _)| specificity);
        let exact_zone =
            exact_match.map_or_else(|| self.files.default.clone(), |(_, rule)| rule.zone.clone());

        let caseless_path = caseless_normalized(path);
        let mut cross_spelling_matches = Vec::new();
        let mut selected_zone = exact_zone.clone();
        for rule in active_rules {
            if self.views.narrows_zone(&exact_zone, &rule.zone)
                || exact_pattern_matches_path(&rule.path, path)
            {
                continue;
            }
            let Some(specificity) =
                caseless_pattern_specificity(&rule.path, caseless_path.as_ref())
            else {
                continue;
            };
            if specificity <= exact_specificity {
                continue;
            }
            selected_zone = self.views.narrow_zone(&selected_zone, &rule.zone);
            cross_spelling_matches.push((specificity, *rule));
        }

        let selected_rule = if selected_zone == exact_zone {
            exact_match.map(|(_, rule)| rule)
        } else {
            cross_spelling_matches
                .into_iter()
                .filter(|(_, rule)| rule.zone == selected_zone)
                .max_by_key(|(specificity, _)| *specificity)
                .map(|(_, rule)| rule)
        };
        (selected_zone, selected_rule)
    }

    fn active_rules_skipping(&self, skipped_rule: Option<usize>) -> Vec<&RepoConfigFileRule> {
        let mut seen = HashSet::with_capacity(self.files.rules.len());
        let mut active = Vec::with_capacity(self.files.rules.len());
        for (index, rule) in self.files.rules.iter().enumerate().rev() {
            if skipped_rule == Some(index) || !seen.insert(rule.path.as_str()) {
                continue;
            }
            active.push(rule);
        }
        active.reverse();
        active
    }

    pub fn history_rewrites_added_since(
        &self,
        previous: Option<&RepoConfig>,
    ) -> Vec<HistoryRewriteRequest> {
        self.history
            .rewrites
            .iter()
            .filter(|rewrite| {
                previous.is_none_or(|previous| !previous.history.rewrites.contains(rewrite))
            })
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfigFiles {
    pub default: ZoneId,
    #[serde(default)]
    pub rules: Vec<RepoConfigFileRule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfigFileRule {
    pub path: String,
    pub zone: ZoneId,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfigHistory {
    #[serde(default)]
    pub rewrites: Vec<HistoryRewriteRequest>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfigDependencies {
    #[serde(default)]
    pub roots: Vec<String>,
}

impl RepoConfigDependencies {
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRewriteRequest {
    pub path: String,
    pub action: HistoryRewriteAction,
}

impl HistoryRewriteRequest {
    pub(crate) fn matches_path(&self, path: &ScopePath) -> bool {
        pattern_matches_path(&self.path, path.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum HistoryRewriteAction {
    RedactHistory { to: ZoneId },
}

impl HistoryRewriteAction {
    pub fn redacted_zone(&self, historical: &Views, current: &Views, zone: &ZoneId) -> ZoneId {
        let Self::RedactHistory { to } = self;
        let readers = |target: &ZoneId| {
            historical
                .iter()
                .map(|definition| &definition.id)
                .filter(|view| historical.reads_zone(view, target))
                .collect::<Vec<_>>()
        };
        let permitted = |view: &ViewId| current.reads_zone(view, to);
        if readers(zone).into_iter().all(permitted) {
            zone.clone()
        } else if historical.has_zone(to)
            && readers(to)
                .into_iter()
                .all(|view| historical.reads_zone(view, zone) && permitted(view))
        {
            to.clone()
        } else {
            historical.full_only_zone().clone()
        }
    }
}

pub fn validate_config_path(path: &str) -> Result<ScopePath, RepoConfigError> {
    let parsed = ScopePath::parse(path).map_err(|error| match error {
        ScopePathError::RelativePath => RepoConfigError::RelativePath,
        ScopePathError::InvalidSegment => RepoConfigError::InvalidSegment,
    })?;
    if parsed.as_str() != path || path.trim() != path {
        return Err(RepoConfigError::InvalidSegment);
    }
    Ok(parsed)
}

pub fn repo_config_fingerprint(config: &RepoConfig) -> Result<String, serde_json::Error> {
    let bytes = serde_json::to_vec(config)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

pub fn is_repo_config_fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_config_pattern(pattern: &str) -> Result<(), RepoConfigError> {
    if let Some(base) = pattern.strip_suffix("/**") {
        validate_config_path(base)?;
        return Ok(());
    }
    validate_config_path(pattern)?;
    Ok(())
}

pub(crate) fn pattern_matches_path(pattern: &str, path: &str) -> bool {
    let caseless_path = caseless_normalized(path);
    caseless_pattern_specificity(pattern, caseless_path.as_ref()).is_some()
}

pub(crate) fn has_differently_spelled_ancestor<'a>(
    pattern: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> bool {
    let base = pattern_base_path(pattern);
    let caseless_base = caseless_normalized(base);
    candidates.into_iter().any(|ancestor| {
        let ancestor_base = pattern_base_path(ancestor);
        !is_at_or_below(base, ancestor_base)
            && is_at_or_below(
                caseless_base.as_ref(),
                caseless_normalized(ancestor_base).as_ref(),
            )
    })
}

fn exact_pattern_matches_path(pattern: &str, path: &str) -> bool {
    let base = pattern_base_path(pattern);
    if pattern.ends_with("/**") {
        is_at_or_below(path, base)
    } else {
        path == base
    }
}

fn caseless_pattern_specificity(pattern: &str, caseless_path: &str) -> Option<usize> {
    let caseless_base = caseless_normalized(pattern_base_path(pattern));
    let matches = if pattern.ends_with("/**") {
        is_at_or_below(caseless_path, caseless_base.as_ref())
    } else {
        caseless_path == caseless_base.as_ref()
    };
    matches.then_some(caseless_base.len())
}

fn is_at_or_below(path: &str, base: &str) -> bool {
    path == base
        || path
            .strip_prefix(base)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn caseless_normalized(value: &str) -> Cow<'_, str> {
    if value.is_ascii() {
        return if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
            Cow::Owned(value.to_ascii_lowercase())
        } else {
            Cow::Borrowed(value)
        };
    }
    let decomposing = DecomposingNormalizerBorrowed::new_nfd();
    let decomposed: String = decomposing.normalize_iter(value.chars()).collect();
    let folded = UniCase::unicode(decomposed.as_str()).to_folded_case();
    Cow::Owned(decomposing.normalize_iter(folded.chars()).collect())
}

pub(crate) fn pattern_base_path(pattern: &str) -> &str {
    pattern.strip_suffix("/**").unwrap_or(pattern)
}

#[cfg(test)]
#[path = "repo_config_tests.rs"]
mod tests;
