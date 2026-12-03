use crate::{
    go_manifest::{GoModule, GoWorkspace},
    go_replace::{GoEffectiveReplacements, GoReplacements},
    paths::is_within,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum GoContext {
    Module(usize),
    Workspace(usize),
}

#[derive(Default)]
pub(crate) struct GoRequirements<'i> {
    pub(crate) versions: HashMap<&'i str, BTreeSet<&'i str>>,
    pub(crate) excluded: HashSet<&'i str>,
    pub(crate) open: bool,
}

pub(crate) struct GoRules<'i> {
    pub(crate) required: GoRequirements<'i>,
    pub(crate) overrides: GoReplacements<'i>,
    pub(crate) declared: GoReplacements<'i>,
}

impl<'i> GoRules<'i> {
    fn effective(&self) -> GoEffectiveReplacements<'_, 'i> {
        GoEffectiveReplacements {
            overrides: &self.overrides,
            declared: &self.declared,
        }
    }
}

pub(crate) struct GoBuilds<'i> {
    pub(crate) rules: BTreeMap<GoContext, GoRules<'i>>,
    pub(crate) contexts: Vec<Vec<GoContext>>,
}

impl<'i> GoBuilds<'i> {
    pub(crate) fn new(
        modules: &'i [GoModule],
        workspaces: &'i [GoWorkspace],
        main_modules: &BTreeSet<usize>,
    ) -> Self {
        let directories = modules
            .iter()
            .enumerate()
            .map(|(index, module)| (module.directory.as_str(), index))
            .collect::<HashMap<_, _>>();
        let own = (0..modules.len())
            .map(|module| own_contexts(modules, workspaces, module))
            .collect::<Vec<_>>();
        let rules = own
            .iter()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|context| (context, rules(modules, workspaces, &directories, context)))
            .collect::<BTreeMap<_, _>>();
        let targets = rules
            .iter()
            .map(|(context, rules)| {
                let targets = rules
                    .effective()
                    .local_targets()
                    .filter_map(|directory| directories.get(directory).copied())
                    .filter(|module| !own[*module].contains(context))
                    .collect::<BTreeSet<_>>();
                (*context, targets)
            })
            .collect::<BTreeMap<_, _>>();
        let dependencies = targets.values().flatten().copied().collect::<BTreeSet<_>>();
        let mut contexts = (0..modules.len())
            .map(|module| {
                let independent = main_modules.contains(&module)
                    || matches!(own[module].as_slice(), [GoContext::Workspace(_), ..])
                    || !dependencies.contains(&module);
                if independent {
                    own[module].iter().copied().collect()
                } else {
                    BTreeSet::new()
                }
            })
            .collect::<Vec<BTreeSet<_>>>();
        let roots = contexts.iter().flatten().copied().collect::<BTreeSet<_>>();
        for root in roots {
            for module in &targets[&root] {
                contexts[*module].insert(root);
            }
        }
        let contexts = contexts
            .into_iter()
            .zip(own)
            .map(|(reached, own)| {
                if reached.is_empty() {
                    own
                } else {
                    reached.into_iter().collect()
                }
            })
            .collect();
        Self { rules, contexts }
    }
}

fn own_contexts(modules: &[GoModule], workspaces: &[GoWorkspace], module: usize) -> Vec<GoContext> {
    let directory = &modules[module].directory;
    let listing = workspaces
        .iter()
        .enumerate()
        .filter(|(_, workspace)| workspace.modules.contains(directory));
    let contexts = match listing
        .clone()
        .find(|(_, workspace)| is_within(&workspace.directory, directory))
    {
        Some((ancestor, _)) => vec![GoContext::Workspace(ancestor)],
        None => listing
            .map(|(index, _)| GoContext::Workspace(index))
            .collect(),
    };
    if contexts.is_empty() {
        vec![GoContext::Module(module)]
    } else {
        contexts
    }
}

fn rules<'i>(
    modules: &'i [GoModule],
    workspaces: &'i [GoWorkspace],
    directories: &HashMap<&str, usize>,
    context: GoContext,
) -> GoRules<'i> {
    let (members, overrides, declared) = match context {
        GoContext::Module(module) => (
            vec![&modules[module]],
            GoReplacements::new(&modules[module].replacements),
            GoReplacements::default(),
        ),
        GoContext::Workspace(workspace) => {
            let workspace = &workspaces[workspace];
            let members = modules
                .iter()
                .filter(|module| workspace.modules.contains(&module.directory))
                .collect::<Vec<_>>();
            let declared =
                GoReplacements::new(members.iter().flat_map(|member| &member.replacements));
            (
                members,
                GoReplacements::new(&workspace.replacements),
                declared,
            )
        }
    };
    let required = requirements(
        modules,
        directories,
        members,
        &GoEffectiveReplacements {
            overrides: &overrides,
            declared: &declared,
        },
    );
    GoRules {
        required,
        overrides,
        declared,
    }
}

fn requirements<'i>(
    modules: &'i [GoModule],
    directories: &HashMap<&str, usize>,
    mut reached: Vec<&'i GoModule>,
    replacements: &GoEffectiveReplacements<'_, 'i>,
) -> GoRequirements<'i> {
    let exclusions = reached
        .iter()
        .flat_map(|module| &module.exclusions)
        .map(|(path, version)| (path.as_str(), version.as_str()))
        .collect::<HashSet<_>>();
    let mut seen = reached
        .iter()
        .map(|module| module.directory.as_str())
        .collect::<HashSet<_>>();
    let mut next = 0;
    while let Some(module) = reached.get(next).copied() {
        next += 1;
        for (path, version) in &module.requirements {
            for directory in replacements.local_targets_of(path, version) {
                if let Some(target) = directories.get(directory)
                    && seen.insert(directory)
                {
                    reached.push(&modules[*target]);
                }
            }
        }
    }
    let paths = reached
        .iter()
        .map(|module| module.path.as_str())
        .collect::<HashSet<_>>();
    let mut required = GoRequirements::default();
    for (path, version) in reached.iter().flat_map(|module| &module.requirements) {
        required.versions.entry(path).or_default().insert(version);
        if exclusions.contains(&(path.as_str(), version.as_str())) {
            required.excluded.insert(path);
        }
        required.open |= !paths.contains(path.as_str())
            && replacements
                .local_targets_of(path, version)
                .next()
                .is_none();
    }
    required
}
