use crate::{tests::*, *};

fn embedding_package(sources: usize, assets: usize) -> Vec<(String, String)> {
    let mut files = vec![("go.mod".to_owned(), "module example.com/app\n".to_owned())];
    files.extend((0..sources).map(|index| {
        (
            format!("assets/source{index}.go"),
            "package assets\n\nimport \"embed\"\n\n//go:embed static/*\nvar files embed.FS\n"
                .to_owned(),
        )
    }));
    files.extend(
        (0..assets).map(|index| (format!("assets/static/asset{index}.txt"), String::new())),
    );
    files
}

fn repository_gaps(result: &AdapterResult) -> Vec<&AdapterGap> {
    result
        .gaps
        .iter()
        .filter(|gap| gap.path.is_empty() && gap.reason == EDGE_BUDGET_EXHAUSTED)
        .collect()
}

#[test]
fn go_embed_fanout_stops_at_the_shared_edge_budget_with_a_repository_gap() {
    let files = embedding_package(500, 500);
    let borrowed = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(result.edges.len(), MAX_ADAPTER_EDGES);
    assert!(result.edge_budget_exhausted());
    assert_eq!(repository_gaps(&result).len(), 1, "{:?}", result.gaps);
}

#[test]
fn adapters_within_their_edge_budget_report_no_exhaustion() {
    let files = embedding_package(2, 2);
    let borrowed = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect::<Vec<_>>();
    let (files, tracked) = snapshot(&borrowed);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(result.edges.len(), 10);
    assert!(!result.edge_budget_exhausted());
    assert!(repository_gaps(&result).is_empty());
}

#[test]
fn path_reference_and_python_adapters_stop_at_their_edge_budget() {
    let (files, tracked) = snapshot(&[
        ("Dockerfile", "COPY a.sh b.sh c.sh /\n"),
        ("a.sh", ""),
        ("b.sh", ""),
        ("c.sh", ""),
        ("main.py", "import a\nimport b\nimport c\n"),
        ("a.py", ""),
        ("b.py", ""),
        ("c.py", ""),
    ]);

    for result in [
        analyze_path_references(&files, &tracked, 2),
        analyze_python(&files, &tracked, 2),
    ] {
        assert_eq!(result.edges.len(), 2);
        assert!(result.edge_budget_exhausted());
        assert_eq!(repository_gaps(&result).len(), 1, "{:?}", result.gaps);
    }
}
