use crate::{analyze_python, python_lexer::FORMATTED_NESTING_EXCEEDED, tests::snapshot};

#[test]
fn a_huge_invalid_import_literal_yields_a_bounded_diagnostic() {
    let literal = "-".repeat(1024 * 1024);
    let source = format!("import importlib\nimportlib.import_module('{literal}')\n");
    let (files, tracked) = snapshot(&[("app/main.py", &source)]);
    let result = analyze_python(&files, &tracked, 100);
    let reasons = result
        .gaps
        .iter()
        .map(|gap| gap.reason.as_str())
        .collect::<Vec<_>>();
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].starts_with("unsupported dynamic import literal: ---"));
    assert!(reasons[0].ends_with("..."));
    assert!(reasons[0].chars().count() <= 200, "{}", reasons[0].len());
}

#[test]
fn deeply_nested_format_specs_stop_with_a_file_gap_instead_of_overflowing() {
    let depth = 500;
    let source = format!(
        "x = f\"{}{}\"\nimport app.other\n",
        "{0:".repeat(depth),
        "}".repeat(depth)
    );
    let (files, tracked) = snapshot(&[("app/main.py", &source), ("app/other.py", "")]);
    let result = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || analyze_python(&files, &tracked, 100))
        .unwrap()
        .join()
        .unwrap();
    assert!(
        result
            .gaps
            .iter()
            .any(|gap| gap.path == "app/main.py" && gap.reason == FORMATTED_NESTING_EXCEEDED),
        "{:?}",
        result.gaps
    );
}

#[test]
fn shallow_nested_format_specs_still_lex_their_fields() {
    let source = "x = f\"{0:{0:{0}}}\"\nimport app.other\n";
    let (files, tracked) = snapshot(&[("app/main.py", source), ("app/other.py", "")]);
    let result = analyze_python(&files, &tracked, 100);
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
    assert!(
        result
            .edges
            .iter()
            .any(|edge| edge.source_key == "app/main.py" && edge.target_key == "app/other.py")
    );
}
