mod go;
mod go_source;
mod path_refs;
mod paths;
mod python;
mod python_lexer;
mod python_roots;
mod types;

#[cfg(test)]
mod tests;

pub use go::{analyze_go, is_go_input};
pub use path_refs::{analyze_path_references, scans_path_references};
pub use python::{analyze_python, is_python_input};
pub use types::{
    AdapterEdge, AdapterEdgeKind, AdapterEdgePrecision, AdapterEntry, AdapterGap, AdapterInputFile,
    AdapterLanguage, AdapterNode, AdapterNodeKind, AdapterResult,
};
