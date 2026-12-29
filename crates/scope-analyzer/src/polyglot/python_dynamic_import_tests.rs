use super::{python_lexer::NESTING_EXCEEDED, tests::*, *};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

pub(crate) const ENTRY: &str = "__main__.py";
pub(crate) const PLUGIN: &str = "plugin.py";

pub(crate) fn analyze(entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (ENTRY, entry),
        (PLUGIN, "import secret\n"),
        ("secret.py", ""),
        ("plugins/__init__.py", ""),
        ("plugins/extra.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_EDGES)
}

pub(crate) fn loaded_files(result: &AdapterResult) -> BTreeSet<String> {
    result
        .edges
        .iter()
        .filter(|edge| edge.source_key == ENTRY && edge.target_kind == NodeKind::File)
        .map(|edge| edge.target_key.clone())
        .collect()
}

#[test]
fn python_dynamic_imports_through_bound_loaders_resolve_literal_modules() {
    let cases = [
        (
            "from importlib import import_module as load; load('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "import importlib as il\nil.import_module('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "import importlib.util\nimportlib.import_module(\"plugin\")\n",
            vec![PLUGIN],
        ),
        (
            "from importlib import (\n    reload,\n    import_module,\n)\nimport_module('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "import builtins as b\nb.__import__('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "from builtins import __import__ as imp\nimp('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "__import__('plugin', globals(), locals(), [], 0)\n",
            vec![PLUGIN],
        ),
        (
            "import importlib\nimportlib.import_module('.extra', 'plugins')\n",
            vec!["plugins/__init__.py", "plugins/extra.py"],
        ),
        (
            "import importlib\nimportlib.import_module('.extra', package='plugins')\n",
            vec!["plugins/__init__.py", "plugins/extra.py"],
        ),
        (
            "import importlib\nimportlib.import_module(name='plugin', package=pkg)\n",
            vec![PLUGIN],
        ),
        (
            "import_module('plugin')\nloader.import_module('plugin')\n",
            vec![],
        ),
        (
            "import importlib.util as u\nu.import_module('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as os\nimport os.path as p\nos('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "importlib = object()\nimport importlib.util as u\nimportlib.import_module('plugin')\n",
            vec![],
        ),
        ("value = f\"{__import__('plugin')}\"\n", vec![PLUGIN]),
        (
            "from importlib import import_module as load\nvalue = f\"{load('plugin')}\"\n",
            vec![PLUGIN],
        ),
        (
            "value = f'''{{literal}} {width!r:>{__import__(\"plugin\")}}'''\n",
            vec![PLUGIN],
        ),
        (
            "value = rf\"{f'{__import__(\"plugin\")=}'}\"\n",
            vec![PLUGIN],
        ),
        ("value = f\"{{__import__('plugin')}}\"\n", vec![]),
        ("value = rf\"\\{__import__('plugin')}\"\n", vec![PLUGIN]),
        ("value = f\"\\{__import__('plugin')}\"\n", vec![PLUGIN]),
        (
            "value = f\"\\N{{DASH}}{__import__('plugin')}\"\n",
            vec![PLUGIN],
        ),
        ("value = f\"\\N{DASH}\\{{__import__('plugin')}}\"\n", vec![]),
    ];
    for (entry, expected) in cases {
        let result = analyze(entry);

        assert_eq!(
            loaded_files(&result),
            expected.into_iter().map(ToOwned::to_owned).collect(),
            "{entry}"
        );
        assert!(
            result.gaps.iter().all(|gap| gap.path != ENTRY),
            "{entry}: {:?}",
            result.gaps
        );
    }
}

#[test]
fn python_dynamic_imports_through_bound_loaders_with_unknown_modules_are_gaps() {
    let cases = [
        (
            "from importlib import import_module as load\nload(dynamic_name)\n",
            "dynamic import with a non-literal module: load",
        ),
        (
            "import importlib\nimportlib.import_module(f'{name}')\n",
            "dynamic import with a non-literal module: import_module",
        ),
        (
            "import importlib\nimportlib.import_module('.extra', package)\n",
            "dynamic relative import .extra with a non-literal package: import_module",
        ),
        (
            "import importlib\nimportlib.import_module('..extra', 'plugins')\n",
            "unsupported dynamic import literal: ..extra",
        ),
        (
            "__import__('.extra')\n",
            "unsupported dynamic import literal: .extra",
        ),
        (
            "value = f\"{__import__(dynamic_name)}\"\n",
            "dynamic import with a non-literal module: __import__",
        ),
        (
            "__import__(f\"plug{x}\")\n",
            "dynamic import with a non-literal module: __import__",
        ),
    ];
    for (entry, reason) in cases {
        let result = analyze(entry);

        assert_eq!(result.gaps, BTreeSet::from([gap(ENTRY, reason)]), "{entry}");
        assert!(loaded_files(&result).is_empty(), "{entry}");
    }
}

#[test]
fn python_files_are_read_up_to_the_nesting_python_accepts() {
    let nested = |outer: usize, inner: usize| {
        format!(
            "import plugin\nvalue = {}f\"{{{}1{}}}\"{}\nimport plugins.extra\n",
            "(".repeat(outer),
            "[".repeat(inner),
            "]".repeat(inner),
            ")".repeat(outer),
        )
    };
    let everything = [PLUGIN, "plugins/__init__.py", "plugins/extra.py"];
    for (outer, inner, expected, gaps) in [
        (200, 0, &everything[..], vec![]),
        (120, 80, &everything[..], vec![]),
        (201, 0, &[PLUGIN][..], vec![NESTING_EXCEEDED]),
        (120, 81, &[PLUGIN][..], vec![NESTING_EXCEEDED]),
    ] {
        let result = analyze(&nested(outer, inner));

        assert_eq!(
            loaded_files(&result),
            expected.iter().map(|path| path.to_string()).collect(),
            "{outer} {inner}"
        );
        assert_eq!(
            result.gaps,
            gaps.into_iter().map(|reason| gap(ENTRY, reason)).collect(),
            "{outer} {inner}"
        );
    }
}

fn analyze_fromlist(initializer: &str, entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (ENTRY, entry),
        ("pkg/__init__.py", initializer),
        ("pkg/helper.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_EDGES)
}

#[test]
fn python_builtin_imports_load_literal_fromlist_submodules() {
    let cases = [
        (
            "",
            "__import__('pkg', fromlist=['helper'])\n",
            vec!["pkg/__init__.py", "pkg/helper.py"],
        ),
        (
            "",
            "import builtins\nbuiltins.__import__('pkg', None, None, ('helper',), 0)\n",
            vec!["pkg/__init__.py", "pkg/helper.py"],
        ),
        (
            "def helper():\n    pass\n",
            "__import__('pkg', fromlist=['helper'])\n",
            vec!["pkg/__init__.py"],
        ),
        (
            "__all__ = ['helper']\n",
            "__import__('pkg', fromlist=['*'])\n",
            vec!["pkg/__init__.py", "pkg/helper.py"],
        ),
        (
            "",
            "__import__('pkg', fromlist=None, level=0)\n",
            vec!["pkg/__init__.py"],
        ),
    ];
    for (initializer, entry, expected) in cases {
        let result = analyze_fromlist(initializer, entry);

        assert_eq!(
            loaded_files(&result),
            expected.into_iter().map(ToOwned::to_owned).collect(),
            "{entry}"
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

const PACKAGE_MAIN: &str = "pkg/__main__.py";

fn analyze_package_main(entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (PACKAGE_MAIN, entry),
        ("pkg/__init__.py", ""),
        ("pkg/helper.py", ""),
        ("other/__init__.py", ""),
        ("other/helper.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_EDGES)
}

#[test]
fn python_builtin_imports_with_huge_relative_levels_report_bounded_gaps() {
    for entry in [
        "if False: __import__('x', {'__package__': 'pkg'}, level=1000000000)\n",
        "if False: __import__('x', level=1000000000)\n",
        "if False: __import__('x', {'__package__': 'pkg'}, level=99999999999999999999)\n",
        "if False: __import__('x', level=99999999999999999999)\n",
    ] {
        let result = analyze_package_main(entry);

        assert_eq!(result.gaps.len(), 1, "{entry}: {:?}", result.gaps);
        assert!(
            result.gaps.iter().all(|gap| gap.path == PACKAGE_MAIN
                && gap.reason.len() < 256
                && gap.reason.contains("<relative level ")),
            "{entry}: {:?}",
            result.gaps
        );
    }
}

#[test]
fn python_loaders_behind_reused_expression_names_are_followed_once_per_route() {
    let many = |name: &str| format!("({})", format!("{name}, ").repeat(40));
    let import = "from importlib import import_module as load\n";
    let long_then_short_call = format!(
        "def run():\n    return {}{}{}\n{import}",
        "(lambda a=load: (lambda b=a: (lambda c=b: (lambda d=c: (lambda e=d: ",
        "(lambda f=e: (lambda g=f: (lambda h=g: (lambda i=h: ",
        "[step('plugin') for far in i for step in b])))))))))",
    );
    let long_then_short_assignment = format!(
        "{import}[[[[[[[[[(step := (i, b)) {}\nstep('plugin')\n",
        "for i in h] for h in g] for g in f] for f in e] for e in d] for d in c] for c in b] for b in a] for a in load]",
    );
    let repeated_call = format!(
        "def run():\n    return (lambda near=load: [step('plugin') for far in {} for step in {}])\n{import}",
        many("near"),
        many("far"),
    );
    let repeated_assignment = format!(
        "{import}[(step := {}) for near in cells for far in {}]\nstep('plugin')\n",
        many("far"),
        many("near"),
    );
    let rebound = gap(
        ENTRY,
        "dynamic import through a loader binding that may have been rebound: step",
    );
    for (entry, expected) in [
        (long_then_short_call, vec![rebound.clone()]),
        (long_then_short_assignment, vec![rebound.clone()]),
        (repeated_call, vec![rebound]),
        (repeated_assignment, vec![]),
    ] {
        let result = analyze(&entry);

        assert_eq!(result.gaps, expected.into_iter().collect(), "{entry}");
        assert!(loaded_files(&result).is_empty(), "{entry}");
    }
}

#[test]
fn python_loaders_are_found_after_a_variable_builds_on_itself_many_times() {
    let build = |declared: &str, steps: usize, step: fn(usize) -> String| {
        let steps = (0..steps)
            .map(|index| format!("    tint = blend(tint, {})\n", step(index)))
            .collect::<String>();
        format!(
            "def mix(base):\n{declared}    tint = blend(base, load)\n{steps}    tint('plugin')\nfrom importlib import import_module as load\n"
        )
    };
    let shades = |index: usize| {
        (0..40)
            .map(|shade| format!("shade{index}_{shade}, "))
            .collect::<String>()
    };
    for entry in [
        build("", 5_000, |index| {
            format!("0.{index}, {index}e5, 0x{index}")
        }),
        build("", 120, shades),
        build("    global tint\n", 120, shades),
    ] {
        let started = Instant::now();
        let result = analyze(&entry);
        let elapsed = started.elapsed();

        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                ENTRY,
                "dynamic import through a loader binding that may have been rebound: tint",
            )])
        );
        assert!(loaded_files(&result).is_empty());
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    }
}
