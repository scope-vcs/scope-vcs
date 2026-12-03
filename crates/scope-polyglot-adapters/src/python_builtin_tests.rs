use crate::{tests::*, *};
use std::collections::BTreeSet;

#[test]
fn python_built_in_modules_take_precedence_over_tracked_files() {
    let (files, tracked) = snapshot(&[
        (
            "main.py",
            "import sys\nimport time\nfrom sys import path\nimport math\nimport json\n",
        ),
        ("sys.py", ""),
        ("time.py", ""),
        ("math.py", ""),
        ("json.py", ""),
        ("pkg/__init__.py", ""),
        ("pkg/sys.py", ""),
        ("pkg/mod.py", "from . import sys\nimport cmath\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    let imports = |source: &str| {
        result
            .edges
            .iter()
            .filter(|edge| edge.source_key == source)
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        imports("main.py"),
        BTreeSet::from([
            import("main.py", external("sys")),
            import("main.py", external("time")),
            import("main.py", file("json.py")),
        ])
    );
    assert_eq!(
        imports("pkg/mod.py"),
        BTreeSet::from([
            import("pkg/mod.py", file("pkg/sys.py")),
            import("pkg/mod.py", external("cmath")),
        ])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            "main.py",
            "Python import math names math, which is a built-in or frozen module only on some interpreters, so whether a tracked file shadows it depends on the target interpreter",
        )])
    );
}

#[test]
fn python_frozen_standard_library_modules_report_interpreter_dependent_shadowing() {
    let (files, tracked) = snapshot(&[
        ("main.py", "import os, abc\nimport codecs\n"),
        ("os.py", ""),
        ("abc.py", ""),
        ("pkg/__init__.py", ""),
        ("pkg/os.py", ""),
        ("pkg/mod.py", "from . import os\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    let imports = |source: &str| {
        result
            .edges
            .iter()
            .filter(|edge| edge.source_key == source)
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        imports("main.py"),
        BTreeSet::from([import("main.py", external("codecs"))])
    );
    assert_eq!(
        imports("pkg/mod.py"),
        BTreeSet::from([import("pkg/mod.py", file("pkg/os.py"))])
    );
    let shadowed = |module: &str| {
        gap(
            "main.py",
            &format!(
                "Python import {module} names {module}, which is a built-in or frozen module only on some interpreters, so whether a tracked file shadows it depends on the target interpreter"
            ),
        )
    };
    assert_eq!(
        result.gaps,
        BTreeSet::from([shadowed("os"), shadowed("abc")])
    );
}
