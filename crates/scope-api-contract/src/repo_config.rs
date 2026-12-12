use crate::{ViewId, ZoneId};
use scope_domain::repo_config::HistoryRewriteAction as DomainHistoryRewriteAction;
use scope_domain::views::ViewReaders as DomainViewReaders;
use scope_domain::{repo_config as domain, views as domain_views};

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepoConfig {
        pub kind: String,
        pub version: u64,
        pub zones: Vec<ZoneId>,
        pub views: Vec<ViewDefinition>,
        pub files: RepoConfigFiles,
        #[serde(default)]
        pub history: RepoConfigHistory,
        #[serde(default, skip_serializing_if = "RepoConfigDependencies::is_empty")]
        pub dependencies: RepoConfigDependencies,
    }

    #[derive(Eq, PartialEq)]
    pub struct ViewDefinition {
        pub id: ViewId,
        pub name: String,
        pub zones: ViewZones,
        pub readers: ViewReaders,
    }

    #[derive(Eq, PartialEq)]
    #[serde(untagged)]
    pub enum ViewZones {
        All(String),
        Some(Vec<ZoneId>),
    }
}

wire_enum!(
    #[serde(rename_all = "lowercase")]
    #[cfg_attr(feature = "ts", ts(rename_all = "lowercase"))]
    ViewReaders => DomainViewReaders { Anyone, Assigned }
);

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct Views {
        pub zones: Vec<ZoneId>,
        pub views: Vec<ViewDefinition>,
    }

    #[derive(Eq, PartialEq)]
    pub struct ViewsTransition {
        pub before: Views,
        pub after: Views,
    }
}

impl From<&domain_views::Views> for Views {
    fn from(views: &domain_views::Views) -> Self {
        Self {
            zones: views.zones().iter().cloned().map(Into::into).collect(),
            views: views.iter().map(ViewDefinition::from).collect(),
        }
    }
}

impl From<&domain_views::ViewDefinition> for ViewDefinition {
    fn from(definition: &domain_views::ViewDefinition) -> Self {
        Self {
            id: definition.id.clone().into(),
            name: definition.name.clone(),
            zones: match &definition.zones {
                domain_views::ViewZones::All => ViewZones::All("all".into()),
                domain_views::ViewZones::Some(ids) => {
                    ViewZones::Some(ids.iter().cloned().map(Into::into).collect())
                }
            },
            readers: definition.readers.clone().into(),
        }
    }
}

impl From<&domain_views::ViewsTransition> for ViewsTransition {
    fn from(transition: &domain_views::ViewsTransition) -> Self {
        Self {
            before: Views::from(&transition.before),
            after: Views::from(&transition.after),
        }
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct RepoConfigFiles: From<domain::RepoConfigFiles> {
        pub default: ZoneId => into,
        #[serde(default)]
        pub rules: Vec<RepoConfigFileRule> => into_vec,
    }

    #[derive(Eq, PartialEq)]
    pub struct RepoConfigFileRule: From<domain::RepoConfigFileRule> {
        pub path: String,
        pub zone: ZoneId => into,
    }

    #[derive(Default, Eq, PartialEq)]
    pub struct RepoConfigHistory: From<domain::RepoConfigHistory> {
        #[serde(default)]
        pub rewrites: Vec<HistoryRewriteRequest> => into_vec,
    }

    #[derive(Default, Eq, PartialEq)]
    pub struct RepoConfigDependencies: From<domain::RepoConfigDependencies> {
        #[serde(default)]
        pub roots: Vec<String>,
    }
}

impl RepoConfigDependencies {
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
}

contract_types! {
    #[derive(Eq, PartialEq)]
    pub struct HistoryRewriteRequest: From<domain::HistoryRewriteRequest> {
        pub path: String,
        pub action: HistoryRewriteAction => into,
    }

    #[derive(Eq, PartialEq)]
    #[serde(tag = "kind", rename_all = "kebab-case")]
    #[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "kebab-case"))]
    pub enum HistoryRewriteAction {
        RedactHistory { to: ZoneId },
    }
}

impl From<DomainHistoryRewriteAction> for HistoryRewriteAction {
    fn from(value: DomainHistoryRewriteAction) -> Self {
        match value {
            DomainHistoryRewriteAction::RedactHistory { to } => {
                Self::RedactHistory { to: to.into() }
            }
        }
    }
}

impl From<HistoryRewriteAction> for DomainHistoryRewriteAction {
    fn from(value: HistoryRewriteAction) -> Self {
        match value {
            HistoryRewriteAction::RedactHistory { to } => Self::RedactHistory { to: to.into() },
        }
    }
}

impl From<domain::RepoConfig> for RepoConfig {
    fn from(value: domain::RepoConfig) -> Self {
        let Views { zones, views } = Views::from(&value.views);
        Self {
            kind: value.kind,
            version: value.version,
            zones,
            views,
            files: value.files.into(),
            history: value.history.into(),
            dependencies: value.dependencies.into(),
        }
    }
}

impl TryFrom<RepoConfig> for domain::RepoConfig {
    type Error = scope_domain::error::DomainError;

    fn try_from(value: RepoConfig) -> Result<Self, Self::Error> {
        let bytes =
            serde_json::to_vec(&value).map_err(scope_domain::error::DomainError::invalid_input)?;
        domain::RepoConfig::parse_json(&bytes)
            .map_err(scope_domain::error::DomainError::invalid_input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_wire_config_is_json_identical_to_domain_config() {
        let views = domain_views::Views::builtin();
        let mut domain = domain::RepoConfig::with_default_zone(views.full_only_zone().clone());
        domain.files.rules.push(domain::RepoConfigFileRule {
            path: "/README.md".to_string(),
            zone: views.zones()[0].clone(),
        });
        domain.dependencies.roots.push("/tools/**".to_string());
        domain.history.rewrites.push(domain::HistoryRewriteRequest {
            path: "/secrets/**".to_string(),
            action: domain::HistoryRewriteAction::RedactHistory {
                to: views.full_only_zone().clone(),
            },
        });
        let domain_json = serde_json::to_value(&domain).unwrap();
        let wire = RepoConfig::from(domain.clone());
        assert_eq!(serde_json::to_value(&wire).unwrap(), domain_json);
        assert_eq!(domain::RepoConfig::try_from(wire).unwrap(), domain);
    }

    #[test]
    fn views_transitions_and_history_kinds_match_the_domain_json() {
        let builtin = domain_views::Views::builtin();
        let zones = builtin
            .zones()
            .iter()
            .cloned()
            .chain([domain_views::ZoneId::parse("shared").unwrap()])
            .collect::<Vec<_>>();
        let mut after = builtin.iter().cloned().collect::<Vec<_>>();
        after.push(domain_views::ViewDefinition {
            id: domain_views::ViewId::parse("agent").unwrap(),
            name: "Agent".to_string(),
            zones: domain_views::ViewZones::Some(zones[2..].iter().cloned().collect()),
            readers: domain_views::ViewReaders::Assigned,
        });
        let transition = domain_views::ViewsTransition {
            before: builtin,
            after: domain_views::Views::new(zones, after).unwrap(),
        };
        assert_eq!(
            serde_json::to_value(ViewsTransition::from(&transition)).unwrap(),
            serde_json::to_value(&transition).unwrap()
        );
        assert_eq!(
            serde_json::to_value(crate::HistoryEntryKind::from(
                scope_domain::history::HistoryEntryKind::ViewsChange
            ))
            .unwrap(),
            serde_json::json!("views_change")
        );
    }
}
