use super::{
    go_manifest::{GoModule, GoWorkspace, parse_replace},
    go_replace::{GoReplaceTarget, GoReplacement},
    go_semver::GoVersion,
    text::without_bom,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GoVendorMode {
    Module,
    Workspace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoVendorListing {
    pub(crate) mode: GoVendorMode,
    pub(crate) packages: BTreeSet<String>,
    pub(crate) explicit: BTreeMap<String, String>,
    pub(crate) replacements: BTreeMap<(String, Option<String>), GoReplaceTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoVendorManifest {
    Listed(GoVendorListing),
    Unmaterialized,
    Unlisted,
}

impl GoVendorManifest {
    pub(crate) fn parse(root: &str, content: Option<&str>) -> Self {
        let Some(content) = content else {
            return Self::Unmaterialized;
        };
        let mut mode = GoVendorMode::Module;
        let mut packages = BTreeSet::new();
        let mut explicit = BTreeMap::new();
        let mut replacements = BTreeMap::new();
        let mut current: Option<(String, String)> = None;
        for line in without_bom(content).lines().map(str::trim) {
            if line.is_empty() {
                continue;
            }
            if let Some(annotation) = line.strip_prefix("##") {
                let mut parts = annotation.split(';').map(str::trim);
                if parts.clone().any(|part| part == "workspace") {
                    mode = GoVendorMode::Workspace;
                }
                if parts.any(|part| part == "explicit")
                    && let Some((module, version)) = &current
                {
                    explicit.insert(module.clone(), version.clone());
                }
            } else if let Some(header) = line.strip_prefix('#') {
                let fields: Vec<String> = header.split_whitespace().map(str::to_owned).collect();
                if let Some(arrow) = fields.iter().position(|field| field == "=>") {
                    current = (arrow == 2).then(|| (fields[0].clone(), fields[1].clone()));
                    if let Some(replacement) = parse_replace(root, &fields) {
                        replacements.insert(
                            (replacement.module, replacement.version),
                            replacement.target,
                        );
                    }
                } else if fields.len() == 2 {
                    current = Some((fields[0].clone(), fields[1].clone()));
                } else {
                    current = None;
                }
            } else {
                packages.insert(line.to_owned());
            }
        }
        Self::Listed(GoVendorListing {
            mode,
            packages,
            explicit,
            replacements,
        })
    }
}

pub(crate) fn vendor_listing_matches_module(listing: &GoVendorListing, module: &GoModule) -> bool {
    listing.explicit == module.requirements
        && vendor_replacements_match(
            &listing.replacements,
            &module.requirements,
            &module.replacements,
        )
}

pub(crate) fn vendor_listing_matches_workspace(
    listing: &GoVendorListing,
    workspace: &GoWorkspace,
    modules: &[GoModule],
) -> bool {
    let members: Vec<&GoModule> = modules
        .iter()
        .filter(|module| workspace.modules.contains(&module.directory))
        .collect();
    let member_paths: BTreeSet<&str> = members.iter().map(|module| module.path.as_str()).collect();
    let mut required = BTreeMap::<String, String>::new();
    for member in &members {
        for (path, version) in &member.requirements {
            if member_paths.contains(path.as_str()) {
                continue;
            }
            required
                .entry(path.clone())
                .and_modify(|current| {
                    if !version_at_least(current, version) {
                        *current = version.clone();
                    }
                })
                .or_insert_with(|| version.clone());
        }
    }
    if listing.explicit.len() != required.len()
        || !required.iter().all(|(path, version)| {
            listing
                .explicit
                .get(path)
                .is_some_and(|listed| version_at_least(listed, version))
        })
    {
        return false;
    }
    let mut declared = BTreeMap::<(String, Option<String>), GoReplacement>::new();
    for member in &members {
        for replacement in &member.replacements {
            let target = workspace
                .replacements
                .iter()
                .find(|overriding| {
                    overriding.module == replacement.module && overriding.version.is_none()
                })
                .map_or(&replacement.target, |overriding| &overriding.target);
            declared.insert(
                (replacement.module.clone(), replacement.version.clone()),
                GoReplacement {
                    target: target.clone(),
                    ..replacement.clone()
                },
            );
        }
    }
    for replacement in &workspace.replacements {
        declared.insert(
            (replacement.module.clone(), replacement.version.clone()),
            replacement.clone(),
        );
    }
    let active: Vec<GoReplacement> = declared.into_values().collect();
    vendor_replacements_match(&listing.replacements, &listing.explicit, &active)
}

fn version_at_least(candidate: &str, minimum: &str) -> bool {
    match (GoVersion::parse(candidate), GoVersion::parse(minimum)) {
        (Some(candidate), Some(minimum)) => candidate >= minimum,
        _ => candidate == minimum,
    }
}

fn vendor_replacements_match(
    listed: &BTreeMap<(String, Option<String>), GoReplaceTarget>,
    versions: &BTreeMap<String, String>,
    declared: &[GoReplacement],
) -> bool {
    let declared_ok = declared
        .iter()
        .all(|replacement| match &replacement.version {
            Some(version) => {
                listed.get(&(replacement.module.clone(), Some(version.clone())))
                    == Some(&replacement.target)
            }
            None => {
                if listed
                    .get(&(replacement.module.clone(), None))
                    .is_some_and(|target| target != &replacement.target)
                {
                    return false;
                }
                match versions.get(&replacement.module) {
                    Some(version) => {
                        listed.get(&(replacement.module.clone(), Some(version.clone())))
                            == Some(&replacement.target)
                    }
                    None => {
                        listed.get(&(replacement.module.clone(), None)) == Some(&replacement.target)
                    }
                }
            }
        });
    let listed_ok = listed.iter().all(|((module, version), target)| {
        declared.iter().any(|replacement| {
            replacement.module == *module
                && replacement.target == *target
                && (replacement.version == *version
                    || (replacement.version.is_none() && version.is_some()))
        })
    });
    declared_ok && listed_ok
}
