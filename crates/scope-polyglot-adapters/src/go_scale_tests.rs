use crate::{tests::*, *};
use std::time::{Duration, Instant};

#[test]
fn go_import_resolution_stays_fast_with_many_files_and_replacements() {
    let mut go_mod = String::from("module example.com/app\n\ngo 1.22\n\nreplace (\n");
    for index in 0..5_000 {
        go_mod.push_str(&format!(
            "\texample.com/dep{index} => example.com/fork{index} v1.0.0\n"
        ));
    }
    go_mod.push_str(")\n");
    let mut sources = vec![
        ("go.mod".to_owned(), go_mod),
        ("lib/lib.go".to_owned(), "package lib\n".to_owned()),
    ];
    sources.extend((0..5_000).map(|index| {
        (
            format!("pkg{index}/source.go"),
            "package pkg\n\nimport (\n\t\"fmt\"\n\t\"example.com/app/lib\"\n\t\"example.com/dep7\"\n)\n"
                .to_owned(),
        )
    }));
    let borrowed = sources
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let started = Instant::now();
    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);
    let elapsed = started.elapsed();

    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert_eq!(go_imports_of(&result).len(), 15_000);
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}
