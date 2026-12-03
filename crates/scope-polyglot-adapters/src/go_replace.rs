use crate::{go::module_relative, go_context::GoRequirements, go_semver::GoVersion};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
};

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

struct GoReplacementGroup<'m> {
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

#[derive(Default)]
pub(crate) struct GoReplacements<'m> {
    groups: HashMap<&'m str, Vec<GoReplacementGroup<'m>>>,
}

impl<'m> GoReplacements<'m> {
    pub(crate) fn new(replacements: impl IntoIterator<Item = &'m GoReplacement>) -> Self {
        let mut targets = BTreeMap::<(&str, Option<&str>), BTreeSet<&GoReplaceTarget>>::new();
        for replacement in replacements {
            targets
                .entry((&replacement.module, replacement.version.as_deref()))
                .or_default()
                .insert(&replacement.target);
        }
        let mut groups = HashMap::<&str, Vec<GoReplacementGroup<'m>>>::new();
        for ((module, version), targets) in targets {
            groups.entry(module).or_default().push(GoReplacementGroup {
                module,
                version,
                targets,
            });
        }
        for versions in groups.values_mut() {
            versions.sort_by_key(|group| group.version.is_none());
        }
        Self { groups }
    }

    pub(crate) fn local_targets(&self) -> impl Iterator<Item = &'m str> + '_ {
        self.groups
            .values()
            .flatten()
            .flat_map(|group| group.targets.iter().copied())
            .filter_map(local_directory)
    }

    fn targets_of<'s>(
        &'s self,
        module: &'s str,
        version: &'s str,
    ) -> impl Iterator<Item = &'m GoReplaceTarget> + 's {
        self.groups
            .get(module)
            .into_iter()
            .flatten()
            .filter(move |group| group.version.is_none_or(|replaced| replaced == version))
            .flat_map(|group| group.targets.iter().copied())
    }

    fn shadows(&self, module: &str, version: Option<&str>) -> bool {
        self.groups
            .get(module)
            .into_iter()
            .flatten()
            .any(|group| group.version.is_none() || version.is_some() && group.version == version)
    }

    pub(crate) fn local_targets_of<'s>(
        &'s self,
        module: &'s str,
        version: &'s str,
    ) -> impl Iterator<Item = &'m str> + 's {
        self.targets_of(module, version).filter_map(local_directory)
    }
}

pub(crate) struct GoEffectiveReplacements<'r, 'm> {
    pub(crate) overrides: &'r GoReplacements<'m>,
    pub(crate) declared: &'r GoReplacements<'m>,
}

impl<'r, 'm> GoEffectiveReplacements<'r, 'm> {
    pub(crate) fn local_targets(&self) -> impl Iterator<Item = &'m str> + '_ {
        let declared = self
            .declared
            .groups
            .values()
            .flatten()
            .filter(|group| !self.overrides.shadows(group.module, group.version))
            .flat_map(|group| group.targets.iter().copied())
            .filter_map(local_directory);
        self.overrides.local_targets().chain(declared)
    }

    pub(crate) fn local_targets_of<'s>(
        &'s self,
        module: &'s str,
        version: &'s str,
    ) -> impl Iterator<Item = &'m str> + 's {
        let governing = if self.overrides.targets_of(module, version).next().is_some() {
            self.overrides
        } else {
            self.declared
        };
        governing.local_targets_of(module, version)
    }
}

impl<'m> GoReplacements<'m> {
    pub(crate) fn replaces(
        &self,
        prefix: &str,
        ignored: impl Fn(&str, Option<&str>) -> bool,
    ) -> bool {
        self.groups
            .get(prefix)
            .into_iter()
            .flatten()
            .any(|group| !ignored(group.module, group.version))
    }

    pub(crate) fn find_at(
        &self,
        prefix: &str,
        import: &'m str,
        required: &GoRequirements<'_>,
        ignored: impl Fn(&str, Option<&str>) -> bool,
        unrequired: &'static str,
    ) -> Option<GoReplacementUse<'m>> {
        self.groups
            .get(prefix)
            .into_iter()
            .flatten()
            .filter(|group| !ignored(group.module, group.version))
            .find_map(|group| group.applies(import, required, unrequired))
    }
}

impl<'m> GoReplacementGroup<'m> {
    fn applies(
        &self,
        import: &'m str,
        required: &GoRequirements<'_>,
        unrequired: &'static str,
    ) -> Option<GoReplacementUse<'m>> {
        let relative = module_relative(import, self.module)?;
        let mut targets = self.targets.iter().copied();
        let (Some(target), None) = (targets.next(), targets.next()) else {
            return Some(GoReplacementUse::Conflict {
                module: self.module,
                targets: self.targets.iter().copied().collect(),
            });
        };
        let applies = GoReplacementUse::Applies { target, relative };
        let Some(version) = self.version else {
            return Some(applies);
        };
        let unknown = |reason| GoReplacementUse::VersionUnknown {
            module: self.module,
            version,
            reason,
        };
        let Some(versions) = required.versions.get(self.module) else {
            return Some(unknown(unrequired));
        };
        if required.excluded.contains(self.module) {
            return Some(unknown(
                "main-module exclude directives replace one of its required versions with a version chosen outside the repository",
            ));
        }
        let selected = versions
            .iter()
            .map(|required| GoVersion::parse(required))
            .collect::<Option<Vec<_>>>()
            .and_then(|parsed| parsed.into_iter().max());
        let (Some(selected), Some(replaced)) = (selected, GoVersion::parse(version)) else {
            return versions
                .contains(version)
                .then(|| unknown("its required versions cannot be compared"));
        };
        match selected.cmp(&replaced) {
            Ordering::Equal if required.open => Some(unknown(
                "requirements outside the repository may select a newer version",
            )),
            Ordering::Equal => Some(applies),
            Ordering::Less if required.open => Some(unknown(
                "requirements outside the repository may raise the selected version to it",
            )),
            Ordering::Less | Ordering::Greater => None,
        }
    }
}

fn local_directory(target: &GoReplaceTarget) -> Option<&str> {
    match target {
        GoReplaceTarget::Local(directory) => Some(directory),
        GoReplaceTarget::Remote(_) => None,
    }
}

pub(crate) fn module_prefixes(import: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(import), |current| {
        current.rfind('/').map(|slash| &current[..slash])
    })
}
