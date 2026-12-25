pub(crate) use super::go_vendor::GoVendorManifest;
use super::{
    go::{module_directory_label, module_relative},
    go_context::{GoBuilds, GoContext, GoRequirements, GoRules},
    go_manifest::{GoModule, GoWorkspace, imports_only_listed_vendor_packages},
    go_replace::{GoReplaceTarget, GoReplacementUse, module_prefixes},
    go_standard::is_standard_package,
    go_vendor::{GoVendorMode, vendor_listing_matches_module, vendor_listing_matches_workspace},
    paths::{is_within, join_normalized, parent_directory},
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
    InconsistentVendorManifest(String),
    UnlistedVendorPackage(String),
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

    fn vendor_listing_matches(&self, context: GoContext) -> bool {
        let root = match context {
            GoContext::Module(main) => &self.modules[main].directory,
            GoContext::Workspace(workspace) => &self.workspaces[workspace].directory,
        };
        let Some(GoVendorManifest::Listed(listing)) = self.vendor_manifests.get(root) else {
            return true;
        };
        match context {
            GoContext::Module(main) => vendor_listing_matches_module(listing, &self.modules[main]),
            GoContext::Workspace(workspace) => vendor_listing_matches_workspace(
                listing,
                &self.workspaces[workspace],
                &self.modules,
            ),
        }
    }
}

pub(crate) struct GoResolver<'i> {
    index: &'i GoIndex,
    module_paths: HashMap<&'i str, Vec<&'i str>>,
    builds: GoBuilds<'i>,
    inconsistent_vendor_listings: BTreeSet<GoContext>,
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
        let builds = GoBuilds::new(&index.modules, &index.workspaces, main_modules);
        let inconsistent_vendor_listings = builds
            .rules
            .keys()
            .copied()
            .filter(|context| !index.vendor_listing_matches(*context))
            .collect();
        Self {
            index,
            module_paths,
            builds,
            inconsistent_vendor_listings,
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
            | GoTarget::InconsistentVendorTree(_)
            | GoTarget::InconsistentVendorManifest(_)
            | GoTarget::UnlistedVendorPackage(_)) => target,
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
        let listing_consistent = !self.inconsistent_vendor_listings.contains(&context);
        match context {
            GoContext::Module(main) => {
                let main = &self.index.modules[main];
                main.vendors_by_default()
                    .then(|| {
                        self.vendored(
                            (&main.directory, GoVendorMode::Module, main.go_version),
                            main.requirements.is_empty() && main.replacements.is_empty(),
                            listing_consistent,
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
                    (
                        &workspace.directory,
                        GoVendorMode::Workspace,
                        workspace.go_version,
                    ),
                    false,
                    listing_consistent,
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
        (root, mode, go_version): (&str, GoVendorMode, Option<(u32, u32)>),
        unlisted_consistent: bool,
        listing_consistent: bool,
        importer: &GoModule,
        import: &str,
        main_module: impl Fn(&str) -> bool,
    ) -> Option<GoTarget> {
        let label = || module_directory_label(root).to_owned();
        let packages = match self.index.vendor_manifests.get(root)? {
            GoVendorManifest::Unmaterialized => {
                return Some(GoTarget::UnreadableVendorManifest(label()));
            }
            GoVendorManifest::Listed(listing) if listing.mode == mode => {
                if !listing_consistent {
                    return Some(GoTarget::InconsistentVendorManifest(label()));
                }
                Some(&listing.packages)
            }
            GoVendorManifest::Unlisted if mode == GoVendorMode::Module => {
                if !unlisted_consistent {
                    return Some(GoTarget::InconsistentVendorTree(label()));
                }
                None
            }
            GoVendorManifest::Listed(_) | GoVendorManifest::Unlisted => return None,
        };
        if let Some(target) = self.longest_module(Some(importer), import, main_module) {
            return Some(target);
        }
        let Some(directory) = join_normalized(root, &format!("vendor/{import}"))
            .filter(|directory| self.index.package_directories.contains(directory))
        else {
            return Some(GoTarget::Missing);
        };
        if imports_only_listed_vendor_packages(go_version)
            && !packages.is_some_and(|packages| packages.contains(import))
        {
            return Some(GoTarget::UnlistedVendorPackage(label()));
        }
        Some(GoTarget::Package(directory))
    }

    fn resolve_in_workspace(
        &self,
        rules: &GoRules<'_>,
        workspace: &GoWorkspace,
        module: &GoModule,
        import: &str,
    ) -> GoTarget {
        let required = &rules.required;
        let selected = self.module_providers(Some(module), import, |directory| {
            workspace.modules.contains(directory)
        });
        let ignored = |path: &str, version: Option<&str>| {
            version.is_some()
                && self.module_paths.get(path).is_some_and(|directories| {
                    directories
                        .iter()
                        .any(|directory| workspace.modules.contains(*directory))
                })
                || unselected_replacement(&selected, required, path)
        };
        let replacements = module_prefixes(import)
            .filter_map(|prefix| {
                rules
                    .overrides
                    .find_at(prefix, import, required, ignored, UNREQUIRED_BY_WORKSPACE)
                    .or_else(|| {
                        rules.declared.find_at(
                            prefix,
                            import,
                            required,
                            ignored,
                            UNREQUIRED_BY_WORKSPACE,
                        )
                    })
                    .map(|replacement| (prefix, replacement))
            })
            .collect();
        self.provided(selected, replacements)
    }

    fn resolve_in_module(
        &self,
        rules: &GoRules<'_>,
        main: &GoModule,
        module: &GoModule,
        import: &str,
    ) -> GoTarget {
        let required = &rules.required;
        let selected = self.module_providers(Some(module), import, |directory| {
            directory == main.directory
        });
        let ignored = |path: &str, _: Option<&str>| {
            path == main.path || unselected_replacement(&selected, required, path)
        };
        let replacements = module_prefixes(import)
            .filter_map(|prefix| {
                rules
                    .overrides
                    .find_at(prefix, import, required, ignored, UNREQUIRED_BY_MODULE)
                    .map(|replacement| (prefix, replacement))
            })
            .collect();
        self.provided(selected, replacements)
    }

    fn provided(
        &self,
        selected: Option<GoProviders>,
        replacements: Vec<(&str, GoReplacementUse<'_>)>,
    ) -> GoTarget {
        let found = selected.is_some() || !replacements.is_empty();
        let mut providers = selected.unwrap_or_default();
        providers.retain(|_, provider| {
            replacements
                .iter()
                .all(|(replaced, _)| *replaced != provider.module)
        });
        let mut remotes = Vec::new();
        let mut uncertain = None;
        for (module, replacement) in replacements {
            match replacement {
                GoReplacementUse::Applies {
                    target: GoReplaceTarget::Local(directory),
                    relative,
                } => {
                    if let GoTarget::Package(package) = self.package(directory, relative) {
                        providers.insert(
                            module_directory_label(directory).to_owned(),
                            GoProvider {
                                module: module.to_owned(),
                                package,
                            },
                        );
                    }
                }
                GoReplacementUse::Applies {
                    target: GoReplaceTarget::Remote(module),
                    ..
                } => remotes.push(module.clone()),
                replacement @ (GoReplacementUse::VersionUnknown { .. }
                | GoReplacementUse::Conflict { .. }) => {
                    uncertain.get_or_insert_with(|| self.replaced(replacement));
                }
            }
        }
        if let Some(target) = uncertain {
            return target;
        }
        if !remotes.is_empty() {
            if providers.is_empty() {
                return GoTarget::External;
            }
            return GoTarget::Ambiguous(providers.into_keys().chain(remotes).collect());
        }
        providers_target(found, providers)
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
        self.module_providers(importer, import, eligible)
            .map(|providers| providers_target(true, providers))
    }

    fn module_providers(
        &self,
        importer: Option<&GoModule>,
        import: &str,
        eligible: impl Fn(&str) -> bool,
    ) -> Option<GoProviders> {
        let mut selected = false;
        let mut providers = GoProviders::new();
        for prefix in module_prefixes(import) {
            let Some(rest) = module_relative(import, prefix) else {
                continue;
            };
            let candidates = self
                .module_paths
                .get(prefix)
                .into_iter()
                .flatten()
                .copied()
                .filter(|directory| eligible(directory))
                .collect::<Vec<_>>();
            selected |= !candidates.is_empty();
            let owned = candidates
                .iter()
                .copied()
                .find(|directory| importer.is_some_and(|module| module.directory == *directory));
            for module_directory in owned.map_or(candidates.clone(), |owned| vec![owned]) {
                if let GoTarget::Package(directory) = self.package(module_directory, rest) {
                    providers.insert(
                        module_directory_label(module_directory).to_owned(),
                        GoProvider {
                            module: prefix.to_owned(),
                            package: directory,
                        },
                    );
                }
            }
        }
        selected.then_some(providers)
    }

    fn package(&self, module_directory: &str, relative: &str) -> GoTarget {
        match join_normalized(module_directory, relative) {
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

struct GoProvider {
    module: String,
    package: String,
}

type GoProviders = BTreeMap<String, GoProvider>;

fn providers_target(found: bool, providers: GoProviders) -> GoTarget {
    let mut entries = providers.into_iter();
    match (entries.next(), entries.len()) {
        (None, _) if found => GoTarget::Missing,
        (None, _) => GoTarget::External,
        (Some((_, provider)), 0) => GoTarget::Package(provider.package),
        (Some((first, _)), _) => GoTarget::Ambiguous(
            std::iter::once(first)
                .chain(entries.map(|(label, _)| label))
                .collect(),
        ),
    }
}

fn unselected_replacement(
    selected: &Option<GoProviders>,
    required: &GoRequirements<'_>,
    path: &str,
) -> bool {
    selected
        .as_ref()
        .is_some_and(|providers| providers.len() == 1)
        && !required.versions.contains_key(path)
}
