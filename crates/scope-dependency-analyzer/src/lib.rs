mod config;
pub mod file_memory;
mod findings;
mod jsonc;
#[expect(unsafe_code)]
pub mod memory;
mod paths;
mod resolve;
mod roots;
mod scan;
mod snapshot;
mod snapshot_file_system;

use file_memory::FileMemory;
use findings::{Findings, repository_gap};
use resolve::GroupContext;
pub use roots::{RootDiscovery, discover_js_ts_roots, is_root_source};
use scope_domain::dependency_analysis::{
    AnalyzerOutput, DEPENDENCY_ANALYZER_VERSION, DependencyGap, OVERSIZED_SETTINGS_GAP,
};
use serde::Serialize;
use snapshot::is_source_file;
pub use snapshot::{
    IGNORED_DIRECTORY_NAMES, SNAPSHOT_MANIFEST_FILE, SnapshotManifest, SnapshotManifestEntry,
    is_in_ignored_directory, is_snapshot_manifest_path, write_snapshot_manifest,
};
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
pub const ANALYZE_COMMAND: &str = "__analyze-dependencies";
pub const MANIFEST_FLAG: &str = "--manifest";
const MAX_ANALYZER_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const ANALYZER_THREADS: usize = 2;

mod limits {
    pub(crate) const MAX_CONFIGS: usize = 64;
    pub(crate) const MAX_EDGES: usize = 25_000;
    pub(crate) const MAX_FILES: usize = 20_000;
    pub(crate) const MAX_GAPS: usize = 10_000;
    pub(crate) const MAX_PATH_BYTES: usize = 4_096;
    pub(crate) const MAX_SOURCE_BYTES: u64 =
        scope_domain::dependency_analysis::MAX_ANALYZER_FILE_BYTES;
    pub(crate) const MAX_TOTAL_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
    pub(crate) const MAX_UNSUPPORTED_SOURCES: usize = 5_000;
    pub(crate) const MAX_REFERENCES: usize = 500_000;
    pub(crate) const MAX_CONCURRENT_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
    pub(crate) const RESOLUTION_BATCH: usize = 16_384;
}

pub fn run_requested_analysis(arguments: impl Iterator<Item = OsString>) -> Option<ExitCode> {
    run_analysis_command(arguments, MAX_ANALYZER_MEMORY_BYTES)
}

fn run_analysis_command(
    mut arguments: impl Iterator<Item = OsString>,
    memory_limit_bytes: u64,
) -> Option<ExitCode> {
    let (snapshot, manifest) = match (
        arguments.nth(1),
        arguments.next(),
        arguments.next(),
        arguments.next(),
        arguments.next(),
    ) {
        (Some(command), Some(snapshot), None, None, None) if command == ANALYZE_COMMAND => {
            (PathBuf::from(snapshot), None)
        }
        (Some(command), Some(snapshot), Some(flag), Some(manifest), None)
            if command == ANALYZE_COMMAND && flag == MANIFEST_FLAG =>
        {
            (PathBuf::from(snapshot), Some(PathBuf::from(manifest)))
        }
        _ => return None,
    };
    if let Err(error) = memory::limit(memory_limit_bytes) {
        eprintln!("cannot limit dependency analyzer memory: {error}");
        return Some(ExitCode::FAILURE);
    }
    if let Err(error) = rayon::ThreadPoolBuilder::new()
        .num_threads(ANALYZER_THREADS)
        .build_global()
    {
        eprintln!("cannot limit dependency analyzer threads: {error}");
        return Some(ExitCode::FAILURE);
    }
    let output = match manifest {
        Some(manifest) => analyze_snapshot_with_manifest(&snapshot, &manifest),
        None => analyze_snapshot(&snapshot),
    };
    let written = serde_json::to_writer(std::io::stdout().lock(), &output)
        .map_err(std::io::Error::from)
        .and_then(|()| std::io::stdout().flush());
    Some(if written.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn analyze_snapshot(snapshot: &Path) -> AnalyzerOutput {
    analyze_snapshot_inner(snapshot, None, &FileMemory::default())
}

pub fn analyze_snapshot_with_manifest(snapshot: &Path, manifest: &Path) -> AnalyzerOutput {
    analyze_snapshot_inner(snapshot, Some(manifest), &FileMemory::default())
}

pub fn analyze_snapshot_remembering(
    snapshot: &Path,
    manifest: Option<&Path>,
    memory: &FileMemory,
) -> AnalyzerOutput {
    analyze_snapshot_inner(snapshot, manifest, memory)
}

fn analyze_snapshot_inner(
    snapshot: &Path,
    manifest: Option<&Path>,
    memory: &FileMemory,
) -> AnalyzerOutput {
    let output = match snapshot::inventory(snapshot, manifest) {
        Ok(inventory) => analyze_inventory(&inventory.leaving_out(memory.left_out()), memory),
        Err(error) => incomplete(error.0),
    };
    within_output_budget(output)
}

fn analyze_inventory(inventory: &snapshot::Inventory, memory: &FileMemory) -> AnalyzerOutput {
    let mut findings = Findings::default();
    let discovery = roots::inventory_roots(inventory, None);
    discovery
        .gaps
        .into_iter()
        .for_each(|gap| findings.add_gap(gap));
    let scan = scan::scan_sources(inventory, memory, &mut findings);
    let groups = match config::group_sources_by_config(&scan.resolvable_files, &inventory.configs) {
        Ok(groups) => groups,
        Err(reason) => {
            findings.add_repository_gap(reason);
            let (_, gaps) = findings.into_parts();
            return AnalyzerOutput {
                analyzed_files: scan.analyzed_files,
                unsupported_files: inventory.unsupported_files.clone(),
                gaps,
                discovered_roots: discovery.roots,
                ..incomplete_base()
            };
        }
    };

    let internal_package_names = inventory.internal_package_names();
    let context = GroupContext {
        inventory,
        internal_package_names: &internal_package_names,
        references: &scan.references,
    };
    let mut configs = config::ConfigLoader::new(inventory);
    for (config_path, sources) in &groups {
        let config = match config_path {
            Some(config_path) => match configs.resolution_config(config_path) {
                Ok(config) => Some(config),
                Err(reason) if reason.ends_with(OVERSIZED_SETTINGS_GAP) => {
                    findings.add_repository_gap(OVERSIZED_SETTINGS_GAP.into());
                    None
                }
                Err(reason) => {
                    findings.add_gap(DependencyGap {
                        path: config_path.clone(),
                        reason,
                    });
                    None
                }
            },
            None => None,
        };
        resolve::resolve_group(&context, config.as_ref(), sources, &mut findings);
    }

    let (edges, gaps) = findings.into_parts();
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: scan.analyzed_files,
        unsupported_files: inventory.unsupported_files.clone(),
        edges,
        gaps,
        discovered_roots: discovery.roots,
    }
}

fn incomplete_base() -> AnalyzerOutput {
    AnalyzerOutput {
        analyzer_version: DEPENDENCY_ANALYZER_VERSION.into(),
        analyzed_files: Vec::new(),
        unsupported_files: Vec::new(),
        edges: Vec::new(),
        gaps: Vec::new(),
        discovered_roots: Vec::new(),
    }
}

fn incomplete(reason: String) -> AnalyzerOutput {
    AnalyzerOutput {
        gaps: vec![repository_gap(reason)],
        ..incomplete_base()
    }
}

fn within_output_budget(mut output: AnalyzerOutput) -> AnalyzerOutput {
    if serialized_len(&output) <= MAX_OUTPUT_BYTES {
        return output;
    }
    let reason = "Dependency results were truncated at the 8 MiB output limit.";
    let gap = repository_gap(reason.into());
    let base = AnalyzerOutput {
        analyzer_version: output.analyzer_version.clone(),
        gaps: vec![gap.clone()],
        ..incomplete_base()
    };
    let Some(mut remaining) = MAX_OUTPUT_BYTES.checked_sub(serialized_len(&base)) else {
        return incomplete(reason.into());
    };
    output.gaps.insert(0, gap);
    retain_output_prefix(&mut output.analyzed_files, 0, &mut remaining);
    retain_output_prefix(&mut output.unsupported_files, 0, &mut remaining);
    retain_output_prefix(&mut output.gaps, 1, &mut remaining);
    retain_output_prefix(&mut output.discovered_roots, 0, &mut remaining);
    retain_output_prefix(&mut output.edges, 0, &mut remaining);
    output
}

fn retain_output_prefix<T: Serialize>(
    items: &mut Vec<T>,
    already_counted: usize,
    remaining: &mut usize,
) {
    let mut count = already_counted;
    for item in &items[already_counted..] {
        let bytes = serialized_len(item) + usize::from(count > 0);
        let Some(bytes_left) = remaining.checked_sub(bytes) else {
            break;
        };
        *remaining = bytes_left;
        count += 1;
    }
    items.truncate(count);
}

fn serialized_len(value: &impl Serialize) -> usize {
    #[derive(Default)]
    struct ByteCount(usize);

    impl Write for ByteCount {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut bytes = ByteCount::default();
    serde_json::to_writer(&mut bytes, value).map_or(usize::MAX, |()| bytes.0)
}

#[cfg(test)]
mod tests;
