mod go;
mod go_assembly;
mod go_context;
mod go_embed;
mod go_manifest;
mod go_replace;
mod go_resolve;
mod go_semver;
mod go_source;
mod go_standard;
mod go_vendor;
mod path_refs;
mod paths;
mod python;
mod python_builtins;
mod python_exports;
mod python_expression_locals;
mod python_imports;
mod python_lexer;
mod python_loader_calls;
mod python_loader_flow;
mod python_loader_locals;
mod python_loader_scopes;
mod python_loader_sources;
mod python_loader_values;
mod python_loaders;
mod python_patterns;
mod python_roots;
mod python_sequences;
mod python_strings;
mod text;
mod types;

#[cfg(test)]
mod edge_budget_tests;
#[cfg(test)]
mod go_constraint_tests;
#[cfg(test)]
mod go_directory_tests;
#[cfg(test)]
mod go_scale_tests;
#[cfg(test)]
mod go_standard_tests;
#[cfg(test)]
mod go_vendor_tests;
#[cfg(test)]
mod go_version_replacement_tests;
#[cfg(test)]
mod go_workspace_tests;
#[cfg(test)]
mod python_bounds_tests;
#[cfg(test)]
mod python_builtin_tests;
#[cfg(test)]
mod python_deferred_loader_tests;
#[cfg(test)]
mod python_dynamic_import_tests;
#[cfg(test)]
mod python_export_tests;
#[cfg(test)]
mod python_generic_walrus_tests;
#[cfg(test)]
mod python_loader_alias_tests;
#[cfg(test)]
mod python_loader_binding_tests;
#[cfg(test)]
mod python_loader_flow_tests;
#[cfg(test)]
mod python_loader_scope_write_tests;
#[cfg(test)]
mod python_root_tests;
#[cfg(test)]
mod tests;

pub use go::{analyze_go, is_go_input, is_go_size_limited_input};
pub use path_refs::{analyze_path_references, scans_path_references};
pub use python::{analyze_python, is_python_input};
pub use types::{
    AdapterEdge, AdapterEdgeKind, AdapterEdgePrecision, AdapterEntry, AdapterGap, AdapterInputFile,
    AdapterLanguage, AdapterNode, AdapterNodeKind, AdapterResult, EDGE_BUDGET_EXHAUSTED,
    MAX_ADAPTER_EDGES,
};
