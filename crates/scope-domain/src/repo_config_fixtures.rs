use super::{RepoConfig, RepoConfigFileRule};
use crate::file_rules::FileRules;
use crate::views::fixtures::{assigned, view, zone};
use crate::views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views};

pub(crate) fn with_rules(default: &str, rules: &[(&str, &str)]) -> RepoConfig {
    with_views(Views::builtin(), default, rules)
}

pub(crate) fn zoned_config(
    zones: &[&str],
    views: &[(&str, &[&str])],
    default: &str,
    rules: &[(&str, &str)],
) -> RepoConfig {
    let maintainer = ViewDefinition {
        id: view("maintainer"),
        name: "Maintainers".into(),
        zones: ViewZones::All,
        readers: ViewReaders::Assigned,
    };
    let public = Views::builtin().get(&ViewId::public()).unwrap().clone();
    let definitions = [maintainer, public]
        .into_iter()
        .chain(views.iter().map(|(id, zones)| assigned(id, zones)))
        .collect();
    let zones = zones.iter().map(|id| zone(id)).collect();
    with_views(Views::new(zones, definitions).unwrap(), default, rules)
}

pub(crate) fn with_views(views: Views, default: &str, rules: &[(&str, &str)]) -> RepoConfig {
    let mut config = RepoConfig {
        views,
        ..RepoConfig::with_default_zone(zone(default))
    };
    config.files.rules = file_rules(rules);
    config.validate().unwrap();
    config
}

pub(crate) fn file_rules(rules: &[(&str, &str)]) -> FileRules {
    rules
        .iter()
        .map(|(path, label)| RepoConfigFileRule {
            path: (*path).into(),
            zone: zone(label),
        })
        .collect()
}
