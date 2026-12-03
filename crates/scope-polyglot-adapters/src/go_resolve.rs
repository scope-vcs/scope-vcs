use crate::{
    go::{module_directory_label, module_relative},
    go_context::{GoBuilds, GoContext, GoRules},
    go_manifest::{GoModule, GoWorkspace},
    go_replace::{GoReplaceTarget, GoReplacementUse, module_prefixes},
    go_standard::is_standard_package,
    paths::{is_within, join, parent_directory},
    text::without_bom,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoTarget {
    Package(String),
    Missing,
    External,
    Ambiguous(Vec<String>),
    AmbiguousWorkspaces(Vec<String>),
    AmbiguousBuilds(Vec<String>),
    VersionDependentReplacement {
        module: String,
        version: String,
        reason: &'static str,
    },
    ConflictingReplacements {
        module: String,
        targets: Vec<String>,
    },
    UnreadableVendorManifest(String),
    InconsistentVendorTree(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GoVendorManifest {
    Module,
    Workspace,
    Unmaterialized,
    Unlisted,
}

impl GoVendorManifest {
    pub(crate) fn parse(content: Option<&str>) -> Self {
        match content {
            None => Self::Unmaterialized,
            Some(content)
                if without_bom(content)
                    .lines()
                    .any(|line| line.trim() == "## workspace") =>
            {
                Self::Workspace
            }
            Some(_) => Self::Module,
        }
    }
}

pub(crate) struct GoIndex {
    pub(crate) modules: Vec<GoModule>,
    pub(crate) workspaces: Vec<GoWorkspace>,
    pub(crate) package_directories: BTreeSet<String>,
    pub(crate) module_roots: BTreeSet<String>,
    pub(crate) vendor_manifests: BTreeMap<String, GoVendorManifest>,
}

impl GoIndex {
    pub(crate) fn owning_module(&self, directory: &str) -> Option<usize> {
        self.modules
            .iter()
            .position(|module| is_within(&module.directory, directory))
    }
}

pub(crate) struct GoResolver<'i> {
    index: &'i GoIndex,
    module_paths: HashMap<&'i str, Vec<&'i str>>,
    builds: GoBuilds<'i>,
    resolved: HashMap<Option<usize>, HashMap<String, GoTarget>>,
}

const UNREQUIRED_BY_MODULE: &str = "go.mod does not require it";
const STANDARD_LIBRARY: &str = "the Go standard library";
const UNREQUIRED_BY_WORKSPACE: &str = "no workspace module requires it";

impl<'i> GoResolver<'i> {
    pub(crate) fn new(index: &'i GoIndex, main_modules: &BTreeSet<usize>) -> Self {
        let mut module_paths = HashMap::<&str, Vec<&str>>::new();
        for module in &index.modules {
            module_paths
                .entry(&module.path)
                .or_default()
                .push(&module.directory);
        }
        for directories in module_paths.values_mut() {
            directories.sort_unstable();
        }
        Self {
            index,
            module_paths,
            builds: GoBuilds::new(&index.modules, &index.workspaces, main_modules),
            resolved: HashMap::new(),
        }
    }

    pub(crate) fn resolve(&mut self, importer: Option<usize>, import: &str) -> GoTarget {
        if let Some(target) = self
            .resolved
            .get(&importer)
            .and_then(|resolved| resolved.get(import))
        {
            return target.clone();
        }
        let target = self.uncached(importer, import);
        self.resolved
            .entry(importer)
            .or_default()
            .insert(import.to_owned(), target.clone());
        target
    }

    fn uncached(&self, importer: Option<usize>, import: &str) -> GoTarget {
        let Some(importer) = importer else {
            if is_standard_package(import) {
                return GoTarget::External;
            }
            return self
                .longest_module(None, import, |_| true)
                .unwrap_or(GoTarget::External);
        };
        let contexts = &self.builds.contexts[importer];
        let mut targets = contexts
            .iter()
            .map(|context| self.resolve_in(*context, importer, import));
        let Some(first) = targets.next() else {
            return GoTarget::Missing;
        };
        if targets.all(|target| target == first) {
            return first;
        }
        let workspaces = contexts
            .iter()
            .filter_map(|context| match context {
                GoContext::Workspace(workspace) => Some(self.workspace_label(*workspace)),
                GoContext::Module(_) => None,
            })
            .collect::<Vec<_>>();
        if workspaces.len() == contexts.len() {
            return GoTarget::AmbiguousWorkspaces(workspaces);
        }
        GoTarget::AmbiguousBuilds(
            contexts
                .iter()
                .map(|context| match context {
                    GoContext::Module(module) => format!(
                        "go.mod in {}",
                        module_directory_label(&self.index.modules[*module].directory)
                    ),
                    GoContext::Workspace(workspace) => {
                        format!("go.work in {}", self.workspace_label(*workspace))
                    }
                })
                .collect(),
        )
    }

    fn workspace_label(&self, workspace: usize) -> String {
        module_directory_label(&self.index.workspaces[workspace].directory).to_owned()
    }

    fn resolve_in(&self, context: GoContext, importer: usize, import: &str) -> GoTarget {
        let target = self.resolve_in_build(context, importer, import);
        if !is_standard_package(import) {
            return target;
        }
        if !self.build_provides(context, import) {
            return GoTarget::External;
        }
        match target {
            GoTarget::Package(directory) => GoTarget::Ambiguous(vec![
                STANDARD_LIBRARY.to_owned(),
                module_directory_label(&directory).to_owned(),
            ]),
            GoTarget::Missing => GoTarget::External,
            target @ (GoTarget::External
            | GoTarget::Ambiguous(_)
            | GoTarget::AmbiguousWorkspaces(_)
            | GoTarget::AmbiguousBuilds(_)
            | GoTarget::VersionDependentReplacement { .. }
            | GoTarget::ConflictingReplacements { .. }
            | GoTarget::UnreadableVendorManifest(_)
            | GoTarget::InconsistentVendorTree(_)) => target,
        }
    }

    fn build_provides(&self, context: GoContext, import: &str) -> bool {
        let required = &self.builds.rules[&context].required.versions;
        let main_module = |directory: &str| match context {
            GoContext::Module(main) => directory == self.index.modules[main].directory,
            GoContext::Workspace(workspace) => {
                self.index.workspaces[workspace].modules.contains(directory)
            }
        };
        module_prefixes(import).any(|prefix| {
            required.contains_key(prefix)
                || self.module_paths.get(prefix).is_some_and(|directories| {
                    directories.iter().any(|directory| main_module(directory))
                })
        })
    }

    fn resolve_in_build(&self, context: GoContext, importer: usize, import: &str) -> GoTarget {
        let module = &self.index.modules[importer];
        let rules = &self.builds.rules[&context];
        match context {
            GoContext::Module(main) => {
                let main = &self.index.modules[main];
                main.vendors_by_default()
                    .then(|| {
                        self.vendored(
                            &main.directory,
                            GoVendorManifest::Module,
                            main.requirements.is_empty() && main.replacements.is_empty(),
                            module,
                            import,
                            |directory| directory == main.directory,
                        )
                    })
                    .flatten()
                    .unwrap_or_else(|| self.resolve_in_module(rules, main, module, import))
            }
            GoContext::Workspace(workspace) => {
                let workspace = &self.index.workspaces[workspace];
                self.vendored(
                    &workspace.directory,
                    GoVendorManifest::Workspace,
                    false,
                    module,
                    import,
                    |directory| workspace.modules.contains(directory),
                )
                .unwrap_or_else(|| self.resolve_in_workspace(rules, workspace, module, import))
            }
        }
    }

    fn vendored(
        &self,
        root: &str,
        mode: GoVendorManifest,
        unlisted_consistent: bool,
        importer: &GoModule,
        import: &str,
        main_module: impl Fn(&str) -> bool,
    ) -> Option<GoTarget> {
        let manifest = match self.index.vendor_manifests.get(root)? {
            GoVendorManifest::Unmaterialized => {
                return Some(GoTarget::UnreadableVendorManifest(
                    module_directory_label(root).to_owned(),
                ));
            }
            GoVendorManifest::Unlisted => GoVendorManifest::Module,
            manifest @ (GoVendorManifest::Module | GoVendorManifest::Workspace) => *manifest,
        };
        if manifest != mode {
            return None;
        }
        if self.index.vendor_manifests.get(root) == Some(&GoVendorManifest::Unlisted)
            && !unlisted_consistent
        {
            return Some(GoTarget::InconsistentVendorTree(
                module_directory_label(root).to_owned(),
            ));
        }
        if let Some(target) = self.longest_module(Some(importer), import, main_module) {
            return Some(target);
        }
        join(root, &format!("vendor/{import}"))
            .filter(|directory| self.index.package_directories.contains(directory))
            .map(GoTarget::Package)
    }

    fn resolve_in_workspace(
        &self,
        rules: &GoRules<'_>,
        workspace: &GoWorkspace,
        module: &GoModule,
        import: &str,
    ) -> GoTarget {
        let required = &rules.required;
        let ignored = |path: &str, version: Option<&str>| {
            version.is_some()
                && self.module_paths.get(path).is_some_and(|directories| {
                    directories
                        .iter()
                        .any(|directory| workspace.modules.contains(*directory))
                })
        };
        if let Some(replacement) =
            rules
                .overrides
                .find(import, required, ignored, UNREQUIRED_BY_WORKSPACE)
        {
            return self.replaced(replacement);
        }
        if let Some(target) = self.longest_module(Some(module), import, |directory| {
            workspace.modules.contains(directory)
        }) {
            return target;
        }
        if let Some(replacement) =
            rules
                .declared
                .find(import, required, ignored, UNREQUIRED_BY_WORKSPACE)
        {
            return self.replaced(replacement);
        }
        GoTarget::External
    }

    fn resolve_in_module(
        &self,
        rules: &GoRules<'_>,
        main: &GoModule,
        module: &GoModule,
        import: &str,
    ) -> GoTarget {
        let required = &rules.required;
        if let Some(replacement) = rules.overrides.find(
            import,
            required,
            |path, _| path == main.path,
            UNREQUIRED_BY_MODULE,
        ) {
            return self.replaced(replacement);
        }
        self.longest_module(Some(module), import, |directory| {
            directory == main.directory
        })
        .unwrap_or(GoTarget::External)
    }

    fn replaced(&self, replacement: GoReplacementUse<'_>) -> GoTarget {
        match replacement {
            GoReplacementUse::Applies {
                target: GoReplaceTarget::Local(directory),
                relative,
            } => self.package(directory, relative),
            GoReplacementUse::Applies {
                target: GoReplaceTarget::Remote(_),
                ..
            } => GoTarget::External,
            GoReplacementUse::VersionUnknown {
                module,
                version,
                reason,
            } => GoTarget::VersionDependentReplacement {
                module: module.to_owned(),
                version: version.to_owned(),
                reason,
            },
            GoReplacementUse::Conflict { module, targets } => GoTarget::ConflictingReplacements {
                module: module.to_owned(),
                targets: targets
                    .into_iter()
                    .map(|target| match target {
                        GoReplaceTarget::Local(directory) => module_directory_label(directory),
                        GoReplaceTarget::Remote(module) => module,
                    })
                    .map(ToOwned::to_owned)
                    .collect(),
            },
        }
    }

    fn longest_module(
        &self,
        importer: Option<&GoModule>,
        import: &str,
        eligible: impl Fn(&str) -> bool,
    ) -> Option<GoTarget> {
        module_prefixes(import).find_map(|prefix| {
            let candidates = self
                .module_paths
                .get(prefix)?
                .iter()
                .copied()
                .filter(|directory| eligible(directory))
                .collect::<Vec<_>>();
            let rest = module_relative(import, prefix)?;
            let owned = candidates
                .iter()
                .find(|directory| importer.is_some_and(|module| module.directory == **directory));
            match (owned, candidates.as_slice()) {
                (_, []) => None,
                (Some(directory), _) | (None, [directory]) => Some(self.package(directory, rest)),
                (None, _) => Some(GoTarget::Ambiguous(
                    candidates
                        .iter()
                        .map(|directory| module_directory_label(directory).to_owned())
                        .collect(),
                )),
            }
        })
    }

    fn package(&self, module_directory: &str, relative: &str) -> GoTarget {
        match join(module_directory, relative) {
            Some(directory)
                if self.index.package_directories.contains(&directory)
                    && !self.crosses_module_boundary(module_directory, &directory) =>
            {
                GoTarget::Package(directory)
            }
            Some(_) | None => GoTarget::Missing,
        }
    }

    fn crosses_module_boundary(&self, module_directory: &str, directory: &str) -> bool {
        std::iter::successors(Some(directory), |current| {
            (!current.is_empty()).then(|| parent_directory(current))
        })
        .take_while(|current| *current != module_directory)
        .any(|current| self.index.module_roots.contains(current))
    }
}
