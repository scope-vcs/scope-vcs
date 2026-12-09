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
