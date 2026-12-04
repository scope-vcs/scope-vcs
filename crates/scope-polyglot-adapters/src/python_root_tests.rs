use crate::{tests::*, *};
use std::collections::BTreeSet;

#[test]
fn python_search_roots_keep_their_configured_order() {
    let test = "tests/test_app.py";
    let (files, tracked) = snapshot(&[
        (
            "pyproject.toml",
            "[tool.pytest.ini_options]\npythonpath = [\"b\", \"a\"]\n",
        ),
        ("b/common.py", ""),
        ("a/common.py", ""),
        (test, "import common\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([import(test, file("b/common.py"))])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn python_pytest_search_paths_apply_only_to_test_files() {
    let entry = "__main__.py";
    let test = "tests/test_app.py";
    for pythonpath in ["[\"tests\"]", "[\"tests\", \".\"]"] {
        let (files, tracked) = snapshot(&[
            (
                "pyproject.toml",
                &format!("[tool.pytest.ini_options]\npythonpath = {pythonpath}\n"),
            ),
            ("helper.py", ""),
            ("tests/helper.py", ""),
            (entry, "import helper\n"),
            (test, "import helper\n"),
        ]);

        let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            result.edges,
            BTreeSet::from([
                import(entry, file("helper.py")),
                import(test, file("tests/helper.py")),
            ]),
            "{pythonpath}"
        );
        assert!(result.gaps.is_empty(), "{pythonpath}: {:?}", result.gaps);
    }
}
