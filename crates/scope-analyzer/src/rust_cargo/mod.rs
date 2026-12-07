mod cargo_manifest;
mod module_tree;
mod packages;
mod targets;
mod toml;

use crate::{
    model::{EdgeKind, EdgePrecision, GraphBuilder, GraphNode},
    paths,
    snapshot::Snapshot,
};
use module_tree::{
    CrateReference, IncludeKind, ModuleTarget, SourceContext, SourceFindings, SourceSyntax,
    analyze_source,
};
use packages::CrateRoot;
use rayon::prelude::*;
use std::collections::BTreeSet;

const MAX_TOTAL_SOURCE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct PendingSource {
    file: String,
    module_directory: String,
    syntax: SourceSyntax,
    scope: usize,
    test_only: bool,
}

pub(crate) fn analyze(snapshot: &Snapshot, graph: &mut GraphBuilder) {
    let roots = packages::analyze_packages(snapshot, graph);
    let mut frontier: Vec<PendingSource> = roots
        .iter()
        .enumerate()
        .map(|(scope, root)| PendingSource {
            file: root.file.clone(),
            module_directory: paths::parent(&root.file).to_owned(),
            syntax: SourceSyntax::Module,
            scope,
            test_only: false,
        })
        .collect();
    let mut visited = BTreeSet::new();
    let mut hides_modules = false;
    let mut total_bytes = 0_u64;
    while !frontier.is_empty() {
        let mut admitted = Vec::new();
        for pending in frontier {
            if !visited.insert(pending.clone()) {
                continue;
            }
            let size = snapshot
                .file(&pending.file)
                .map_or(0, |file| file.size_bytes);
            if total_bytes + size > MAX_TOTAL_SOURCE_BYTES {
                hides_modules = true;
                graph.gap(
                    &pending.file,
                    format!(
                        "Rust source was not analyzed: the {MAX_TOTAL_SOURCE_BYTES} byte total input limit was reached."
                    ),
                );
                continue;
            }
            total_bytes += size;
            admitted.push(pending);
        }
        let analyzed: Vec<(PendingSource, Result<SourceFindings, String>)> = admitted
            .into_par_iter()
            .map(|pending| {
                let root = &roots[pending.scope];
                let findings = snapshot.read(&pending.file).and_then(|source| {
                    analyze_source(
                        &source,
                        &SourceContext {
                            file: &pending.file,
                            syntax: pending.syntax,
                            module_directory: &pending.module_directory,
                            package_directory: &root.package_dir,
                            test_only: pending.test_only,
                        },
                    )
                });
                (pending, findings)
            })
            .collect();
        frontier = Vec::new();
        for (pending, findings) in analyzed {
            match findings {
                Ok(findings) => {
                    graph.analyzed(&pending.file);
                    frontier.extend(record_findings(
                        snapshot,
                        graph,
                        &roots[pending.scope],
                        &pending,
                        findings,
                    ));
                }
                Err(reason) => {
                    hides_modules = true;
                    graph.gap(
                        &pending.file,
                        format!("Rust source was not analyzed: {reason}"),
                    );
                }
            }
        }
    }
    if hides_modules {
        let reached = visited
            .iter()
            .map(|pending| pending.file.as_str())
            .collect::<BTreeSet<_>>();
        for file in snapshot
            .paths()
            .filter(|path| path.ends_with(".rs") && !reached.contains(path))
        {
            graph.gap(
                file,
                "Rust source may be a module of a Rust source that was not analyzed.",
            );
        }
    }
}

fn record_findings(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    root: &CrateRoot,
    pending: &PendingSource,
    findings: SourceFindings,
) -> Vec<PendingSource> {
    let source = graph.node(GraphNode::file(&pending.file));
    let mut children = Vec::new();
    for module in findings.modules {
        let Some((child, module_directory)) =
            resolve_module(snapshot, graph, &source, &module.target)
        else {
            continue;
        };
        graph.node(GraphNode::file(&child));
        graph.edge(
            &source,
            &child,
            test_scoped(EdgeKind::Module, module.test_only),
            EdgePrecision::Confirmed,
        );
        children.push(PendingSource {
            file: child,
            module_directory,
            syntax: SourceSyntax::Module,
            scope: pending.scope,
            test_only: module.test_only,
        });
    }
    for include in findings.includes {
        if !snapshot.contains_file(&include.path) {
            if include.precision == EdgePrecision::Heuristic {
                continue;
            }
            graph.gap(
                &source,
                format!(
                    "Included file is missing from the snapshot: {}",
                    include.path
                ),
            );
            continue;
        }
        graph.node(GraphNode::file(&include.path));
        graph.edge(
            &source,
            &include.path,
            test_scoped(EdgeKind::Include, include.test_only),
            include.precision,
        );
        if include.kind == IncludeKind::RustSource {
            children.push(PendingSource {
                module_directory: paths::parent(&include.path).to_owned(),
                file: include.path,
                syntax: SourceSyntax::Inclusion,
                scope: pending.scope,
                test_only: include.test_only,
            });
        }
    }
    record_crate_references(graph, &source, root, &findings.crate_references);
    for reason in findings.gaps {
        graph.gap(&source, reason);
    }
    children
}

fn record_crate_references(
    graph: &mut GraphBuilder,
    source: &str,
    root: &CrateRoot,
    references: &[CrateReference],
) {
    for reference in references {
        if let Some(target) = root.externs(reference.test_only).get(&reference.name) {
            graph.edge(
                source,
                target,
                test_scoped(reference.kind, reference.test_only),
                reference.precision,
            );
        } else if reference.kind == EdgeKind::ExternCrate
            && !matches!(
                reference.name.as_str(),
                "std" | "core" | "alloc" | "proc_macro" | "test"
            )
        {
            graph.gap(
                source,
                format!(
                    "extern crate {} is not a declared Cargo dependency.",
                    reference.name
                ),
            );
        }
    }
}

fn test_scoped(kind: EdgeKind, test_only: bool) -> EdgeKind {
    if test_only { kind.in_test_code() } else { kind }
}

fn resolve_module(
    snapshot: &Snapshot,
    graph: &mut GraphBuilder,
    source: &str,
    module: &ModuleTarget,
) -> Option<(String, String)> {
    match module {
        ModuleTarget::Explicit(path) => {
            if snapshot.contains_file(path) {
                return Some((path.clone(), paths::parent(path).to_owned()));
            }
            graph.gap(
                source,
                format!("Module file from #[path] is missing from the snapshot: {path}"),
            );
            None
        }
        ModuleTarget::Named { directory, name } => {
            let module_directory = paths::join(directory, name)?;
            let flat = format!("{module_directory}.rs");
            let nested = format!("{module_directory}/mod.rs");
            match (
                snapshot.contains_file(&flat),
                snapshot.contains_file(&nested),
            ) {
                (true, false) => Some((flat, module_directory)),
                (false, true) => Some((nested, module_directory)),
                (true, true) => {
                    graph.gap(
                        source,
                        format!("Module {name} is ambiguous between {flat} and {nested}."),
                    );
                    None
                }
                (false, false) => {
                    graph.gap(
                        source,
                        format!("Module {name} has no source file at {flat} or {nested}."),
                    );
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod crate_context_tests;
#[cfg(test)]
mod source_resolution_tests;
#[cfg(test)]
mod tests;
