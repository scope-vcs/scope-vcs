use crate::model::Language;
use rayon::ThreadPoolBuilder;
use scope_dependency_analyzer::{
    file_memory::{FILE_MEMORY_FLAG, FileMemory},
    memory,
};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

const MAX_ANALYZER_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const ANALYZER_THREADS: usize = 2;
const USAGE: &str = "usage: scope-analyzer <snapshot_root> [--manifest <manifest_path>] \
     [--file-memory <directory>] [--languages js-ts,rust,python,go,path-refs] [--format polyglot | --format graph --commit <oid>]";

enum OutputFormat {
    Polyglot,
    Graph { commit_oid: String },
}

struct Invocation {
    snapshot: PathBuf,
    manifest: Option<PathBuf>,
    file_memory: Option<PathBuf>,
    languages: Vec<Language>,
    format: OutputFormat,
}

pub fn run(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let invocation = match parse_arguments(arguments) {
        Ok(invocation) => invocation,
        Err(reason) => {
            eprintln!("{reason}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = memory::limit(MAX_ANALYZER_MEMORY_BYTES) {
        eprintln!("cannot limit analyzer memory: {error}");
        return ExitCode::FAILURE;
    }
    if let Err(error) = ThreadPoolBuilder::new()
        .num_threads(ANALYZER_THREADS)
        .build_global()
    {
        eprintln!("cannot limit analyzer threads: {error}");
        return ExitCode::FAILURE;
    }
    let file_memory = match invocation.file_memory.as_deref().map(FileMemory::open) {
        None => FileMemory::default(),
        Some(Ok(file_memory)) => file_memory,
        Some(Err(error)) => {
            eprintln!("cannot read which files are known: {error}");
            return ExitCode::FAILURE;
        }
    };
    let output = crate::analyze_remembering(
        &invocation.snapshot,
        invocation.manifest.as_deref(),
        &invocation.languages,
        &file_memory,
    );
    if file_memory.needs_a_left_out_file() {
        eprintln!("a file that was left out is needed");
        return ExitCode::FAILURE;
    }
    if let Err(error) = file_memory.save() {
        eprintln!("cannot save what was learned about the files: {error}");
    }
    let mut stdout = io::stdout().lock();
    let written = match &invocation.format {
        OutputFormat::Polyglot => serde_json::to_writer(&mut stdout, &output),
        OutputFormat::Graph { commit_oid } => {
            serde_json::to_writer(&mut stdout, &output.to_dependency_graph(commit_oid))
        }
    }
    .map_err(io::Error::from)
    .and_then(|()| stdout.flush());
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot write analyzer output: {error}");
            ExitCode::FAILURE
        }
    }
}

fn parse_arguments(arguments: impl Iterator<Item = OsString>) -> Result<Invocation, String> {
    let mut snapshot = None;
    let mut manifest = None;
    let mut file_memory = None;
    let mut languages = None;
    let mut format = None;
    let mut commit = None;
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "--manifest" {
            let value = arguments.next().ok_or("--manifest requires a path")?;
            if manifest.replace(PathBuf::from(value)).is_some() {
                return Err("--manifest was given more than once".into());
            }
        } else if argument == FILE_MEMORY_FLAG {
            let value = arguments.next().ok_or("--file-memory requires a path")?;
            if file_memory.replace(PathBuf::from(value)).is_some() {
                return Err("--file-memory was given more than once".into());
            }
        } else if argument == "--languages" {
            let value = arguments.next().ok_or("--languages requires a list")?;
            let value = value.to_str().ok_or("--languages must be UTF-8")?;
            let parsed = value
                .split(',')
                .map(str::parse)
                .collect::<Result<Vec<Language>, _>>()?;
            if parsed.is_empty() || languages.replace(parsed).is_some() {
                return Err("--languages was given more than once".into());
            }
        } else if argument == "--format" {
            let value = arguments.next().ok_or("--format requires a value")?;
            let value = match value.to_str() {
                Some("polyglot") => FormatName::Polyglot,
                Some("graph") => FormatName::Graph,
                _ => return Err("--format must be polyglot or graph".into()),
            };
            if format.replace(value).is_some() {
                return Err("--format was given more than once".into());
            }
        } else if argument == "--commit" {
            let value = arguments.next().ok_or("--commit requires an object id")?;
            let value = value.into_string().map_err(|_| "--commit must be UTF-8")?;
            if value.trim().is_empty() {
                return Err("--commit requires an object id".into());
            }
            if commit.replace(value).is_some() {
                return Err("--commit was given more than once".into());
            }
        } else if argument.to_string_lossy().starts_with("--") {
            return Err(format!("unknown option: {}", argument.to_string_lossy()));
        } else if snapshot.replace(PathBuf::from(argument)).is_some() {
            return Err("only one snapshot root may be given".into());
        }
    }
    let format = match (format.unwrap_or(FormatName::Polyglot), commit) {
        (FormatName::Polyglot, None) => OutputFormat::Polyglot,
        (FormatName::Graph, Some(commit_oid)) => OutputFormat::Graph { commit_oid },
        (FormatName::Polyglot, Some(_)) => return Err("--commit requires --format graph".into()),
        (FormatName::Graph, None) => return Err("--format graph requires --commit".into()),
    };
    Ok(Invocation {
        snapshot: snapshot.ok_or("a snapshot root is required")?,
        manifest,
        file_memory,
        languages: languages.unwrap_or_else(|| Language::ALL.to_vec()),
        format,
    })
}

enum FormatName {
    Polyglot,
    Graph,
}
