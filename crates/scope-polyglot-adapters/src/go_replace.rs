use crate::go::module_relative;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoReplacement {
    pub(crate) module: String,
    pub(crate) version: Option<String>,
    pub(crate) target: GoReplaceTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GoReplaceTarget {
    Local(String),
    Remote(String),
}

pub(crate) struct GoReplacementGroup<'m> {
    module: &'m str,
    version: Option<&'m str>,
    targets: BTreeSet<&'m GoReplaceTarget>,
}

pub(crate) enum GoReplacementUse<'m> {
    Applies {
        target: &'m GoReplaceTarget,
        relative: &'m str,
    },
    VersionUnknown {
        module: &'m str,
        version: &'m str,
        reason: &'static str,
    },
    Conflict {
        module: &'m str,
        targets: Vec<&'m GoReplaceTarget>,
    },
}

pub(crate) fn grouped<'m>(
    replacements: impl IntoIterator<Item = &'m GoReplacement>,
) -> Vec<GoReplacementGroup<'m>> {
    let mut groups = BTreeMap::<(&str, Option<&str>), BTreeSet<&GoReplaceTarget>>::new();
    for replacement in replacements {
        groups
            .entry((&replacement.module, replacement.version.as_deref()))
            .or_default()
            .insert(&replacement.target);
    }
    let mut groups = groups
        .into_iter()
        .map(|((module, version), targets)| GoReplacementGroup {
            module,
            version,
            targets,
        })
        .collect::<Vec<_>>();
    groups.sort_by_key(|group| {
        (
            std::cmp::Reverse(group.module.len()),
            group.version.is_none(),
        )
    });
    groups
}

pub(crate) fn replacement<'m>(
    groups: &[GoReplacementGroup<'m>],
    import: &'m str,
    required_versions: impl Fn(&str) -> BTreeSet<&'m str>,
    unrequired: &'static str,
) -> Option<GoReplacementUse<'m>> {
    groups.iter().find_map(|group| {
        let relative = module_relative(import, group.module)?;
        let mut targets = group.targets.iter().copied();
        let (Some(target), None) = (targets.next(), targets.next()) else {
            return Some(GoReplacementUse::Conflict {
                module: group.module,
                targets: group.targets.iter().copied().collect(),
            });
        };
        let applies = GoReplacementUse::Applies { target, relative };
        let Some(version) = group.version else {
            return Some(applies);
        };
        let required = required_versions(group.module);
        let unknown = |reason| GoReplacementUse::VersionUnknown {
            module: group.module,
            version,
            reason,
        };
        if required.is_empty() {
            Some(unknown(unrequired))
        } else if !required.contains(version) {
            None
        } else if required.len() == 1 {
            Some(applies)
        } else {
            Some(unknown("workspace modules require different versions"))
        }
    })
}
