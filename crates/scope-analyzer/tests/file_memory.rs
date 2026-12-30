use scope_analyzer::{analyze, analyze_remembering, model::Language};
use scope_dependency_analyzer::{
    SnapshotManifest, SnapshotManifestEntry,
    file_memory::{
        ContentId, FileMemory, KNOWN_FINDINGS_FILE, LEARNED_FINDINGS_FILE, MAX_FILE_MEMORY_BYTES,
        SOURCE_CONTENTS_FILE, SourceContent, can_be_left_out, file_id, remembered_files,
    },
    write_snapshot_manifest,
};
use std::{
    collections::BTreeMap,
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io,
    path::Path,
};

type Files = BTreeMap<&'static str, &'static str>;

const PROJECT: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"two\"]\n"),
    (
        "one/Cargo.toml",
        "[package]\nname = \"one\"\n\n[dependencies]\ntwo = { path = \"../two\" }\n",
    ),
    ("one/src/lib.rs", "mod part;\ninclude!(\"snippet.rs\");\n"),
    (
        "one/src/part.rs",
        "mod inner;\nuse two::Thing;\nconst B: &str = include_str!(\"near.json\");\nconst A: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/a.json\"));\n",
    ),
    ("one/src/part/inner.rs", ""),
    ("one/src/near.json", "{}"),
    ("one/src/snippet.rs", "let statement = 1;\n"),
    ("one/a.json", "{}"),
    ("two/Cargo.toml", "[package]\nname = \"two\"\n"),
    ("two/src/lib.rs", "pub struct Thing;\n"),
    (
        "tsconfig.json",
        "{\"compilerOptions\":{\"paths\":{\"~/*\":[\"./web/*\"]}}}",
    ),
    (
        "web/view.ts",
        "import './near'\nimport '~/part'\nexport const same = <T>(value: T) => value\n",
    ),
    ("web/near.ts", ""),
    ("web/part.ts", ""),
];

type Change = (&'static str, fn(&mut Files));

const CHANGES: &[Change] = &[
    ("the file's own text", |files| {
        files.insert("one/src/part.rs", "mod inner;\nfn broken( {\n");
    }),
    ("the file's place", |files| {
        rename(files, "one/src/part.rs", "one/src/part/mod.rs");
    }),
    ("the parent only declares it for tests", |files| {
        files.insert("one/src/lib.rs", "#[cfg(test)]\nmod part;\n");
    }),
    ("the parent looks for its modules elsewhere", |files| {
        files.insert("one/src/lib.rs", "#[path = \"part.rs\"]\nmod part;\n");
    }),
    ("the parent no longer includes it as text", |files| {
        files.insert(
            "one/src/lib.rs",
            "mod part;\n#[path = \"snippet.rs\"]\nmod snippet;\n",
        );
    }),
    ("another package compiles it", |files| {
        files.insert(
            "two/Cargo.toml",
            "[package]\nname = \"two\"\n\n[lib]\npath = \"../one/src/lib.rs\"\n",
        );
    }),
    ("the kind of file", |files| {
        rename(files, "web/view.ts", "web/view.tsx");
    }),
    ("the file it names", |files| {
        files.remove("one/a.json");
    }),
    ("the package it names", |files| {
        files.insert("one/Cargo.toml", "[package]\nname = \"one\"\n");
    }),
    ("the import settings are read from a code file", |files| {
        files.insert("tsconfig.json", "{\"extends\":\"./web/part.ts\"}");
    }),
    ("the import settings", |files| {
        files.insert("tsconfig.json", "{}");
    }),
];

fn rename(files: &mut Files, from: &str, to: &'static str) {
    let text = files.remove(from).unwrap_or_default();
    files.insert(to, text);
}

fn content(text: &str) -> ContentId {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let mut id = ContentId::default();
    id[..8].copy_from_slice(&hasher.finish().to_le_bytes());
    id
}

struct Run {
    output: String,
    learned: Option<Vec<u8>>,
    left_out: usize,
    has_to_read_again: bool,
}

fn run(files: &Files, known: Option<&[u8]>) -> io::Result<Run> {
    let (root, lent) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let remembered = known.map(remembered_files).unwrap_or_default();
    let mut manifest = SnapshotManifest { files: vec![] };
    let mut sources = vec![];
    for (path, text) in files {
        let source = can_be_left_out(path);
        let left_out = source && remembered.contains(&file_id(path, &content(text)));
        if source {
            sources.push(SourceContent {
                path: (*path).to_owned(),
                content: content(text),
                left_out,
            });
        }
        if !left_out {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            fs::create_dir_all(root.path().join(folder))?;
            fs::write(root.path().join(path), text)?;
        }
        manifest.files.push(SnapshotManifestEntry {
            path: (*path).to_owned(),
            size_bytes: text.len() as u64,
            materialized: !left_out,
        });
    }
    let listed = lent.path().join("manifest.json");
    write_snapshot_manifest(&listed, &manifest)?;
    fs::write(
        lent.path().join(SOURCE_CONTENTS_FILE),
        serde_json::to_vec(&sources)?,
    )?;
    if let Some(known) = known {
        fs::write(lent.path().join(KNOWN_FINDINGS_FILE), known)?;
    }
    let memory = FileMemory::open(lent.path())?;
    let output = analyze_remembering(root.path(), Some(&listed), &Language::ALL, &memory);
    memory.save()?;
    Ok(Run {
        output: serde_json::to_string(&output)?,
        learned: fs::read(lent.path().join(LEARNED_FINDINGS_FILE)).ok(),
        left_out: sources.iter().filter(|source| source.left_out).count(),
        has_to_read_again: memory.needs_a_left_out_file(),
    })
}

fn read_everything(files: &Files) -> io::Result<String> {
    let root = tempfile::tempdir()?;
    write_all(root.path(), files)?;
    let output = analyze(root.path(), None, &Language::ALL);
    Ok(serde_json::to_string(&output)?)
}

fn write_all(root: &Path, files: &Files) -> io::Result<()> {
    for (path, text) in files {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        fs::create_dir_all(root.join(folder))?;
        fs::write(root.join(path), text)?;
    }
    Ok(())
}

#[test]
fn unchanged_files_are_neither_needed_nor_read_again() -> io::Result<()> {
    let files = Files::from_iter(PROJECT.iter().copied());
    let first = run(&files, None)?;
    let again = run(&files, first.learned.as_deref())?;
    assert_eq!(again.output, read_everything(&files)?);
    assert!(again.left_out > 0 && !again.has_to_read_again);
    assert!(again.learned.is_none());
    Ok(())
}

#[test]
fn a_known_file_never_hides_a_change_its_findings_depend_on() -> io::Result<()> {
    for (what, change) in CHANGES {
        let mut files = Files::from_iter(PROJECT.iter().copied());
        let before = run(&files, None)?;
        change(&mut files);
        let expected = read_everything(&files)?;
        assert_ne!(expected, before.output, "changed: {what}");
        let after = run(&files, before.learned.as_deref())?;
        if !after.has_to_read_again {
            assert_eq!(after.output, expected, "changed: {what}");
        }
        assert_eq!(run(&files, None)?.output, expected, "changed: {what}");
    }
    Ok(())
}

#[test]
fn damaged_findings_are_read_again() -> io::Result<()> {
    let files = Files::from_iter(PROJECT.iter().copied());
    let first = run(&files, None)?;
    let known = first.learned.unwrap();
    let mut flipped = known.clone();
    let last = flipped.len() - 2;
    flipped[last] ^= 1;
    let damaged = [&known[..known.len() / 2], &flipped, b"", b"nonsense"];
    for damaged in damaged {
        let after = run(&files, Some(damaged))?;
        assert_eq!((after.output, after.left_out), (first.output.clone(), 0));
        assert_eq!(
            after.learned.map(|learned| learned.len()),
            Some(known.len())
        );
    }
    Ok(())
}

#[test]
fn a_file_is_not_half_remembered_when_its_findings_do_not_fit() -> io::Result<()> {
    let lent = tempfile::tempdir()?;
    let source = |path: &str| SourceContent {
        path: path.to_owned(),
        content: content(path),
        left_out: false,
    };
    let sources = serde_json::to_vec(&[source("fits.rs"), source("grows.rs")])?;
    fs::write(lent.path().join(SOURCE_CONTENTS_FILE), sources)?;
    let memory = FileMemory::open(lent.path())?;
    let large = "x".repeat(MAX_FILE_MEMORY_BYTES);
    for (path, seen_as, found) in [
        ("fits.rs", "module", "small"),
        ("grows.rs", "module", "small"),
        ("grows.rs", "text", &large),
    ] {
        let read = memory.findings(path, &[seen_as.as_bytes()], || {
            Ok::<_, io::Error>(found.to_owned())
        });
        assert_eq!(read?, found);
    }
    memory.save()?;
    let learned = fs::read(lent.path().join(LEARNED_FINDINGS_FILE))?;
    let fits = file_id("fits.rs", &content("fits.rs"));
    assert_eq!(remembered_files(&learned), [fits].into());
    Ok(())
}
