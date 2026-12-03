use crate::{
    go_manifest::{GoModule, GoWorkspace},
    go_replace::GoReplacements,
    paths::is_within,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum GoContext {
    Module(usize),
    Workspace(usize),
}

pub(crate) struct GoRules<'i> {
    pub(crate) required: HashMap<&'i str, BTreeSet<&'i str>>,
    pub(crate) overrides: GoReplacements<'i>,
    pub(crate) declared: GoReplacements<'i>,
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
        let own = (0..modules.len())
            .map(|module| own_contexts(modules, workspaces, module))
            .collect::<Vec<_>>();
        let rules = own
            .iter()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|context| (context, rules(modules, workspaces, context)))
            .collect::<BTreeMap<_, _>>();
        let directories = modules
            .iter()
            .enumerate()
            .map(|(index, module)| (module.directory.as_str(), index))
            .collect::<HashMap<_, _>>();
        let targets = rules
            .iter()
            .map(|(context, rules)| {
                let targets = rules
                    .overrides
                    .local_targets()
                    .chain(rules.declared.local_targets())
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
    let mut required = HashMap::<&str, BTreeSet<&str>>::new();
    for (path, version) in members.iter().flat_map(|member| &member.requirements) {
        required.entry(path).or_default().insert(version);
    }
    GoRules {
        required,
        overrides,
        declared,
    }
}
