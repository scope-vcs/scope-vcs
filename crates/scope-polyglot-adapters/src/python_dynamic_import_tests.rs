use crate::{tests::*, *};
use std::collections::BTreeSet;

const ENTRY: &str = "__main__.py";
const PLUGIN: &str = "plugin.py";

fn analyze(entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (ENTRY, entry),
        (PLUGIN, "import secret\n"),
        ("secret.py", ""),
        ("plugins/__init__.py", ""),
        ("plugins/extra.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_ADAPTER_EDGES)
}

fn loaded_files(result: &AdapterResult) -> BTreeSet<String> {
    result
        .edges
        .iter()
        .filter(|edge| edge.source_key == ENTRY && edge.target_kind == AdapterNodeKind::File)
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
    ];
    for (entry, reason) in cases {
        let result = analyze(entry);

        assert_eq!(result.gaps, BTreeSet::from([gap(ENTRY, reason)]), "{entry}");
        assert!(loaded_files(&result).is_empty(), "{entry}");
    }
}

fn analyze_fromlist(initializer: &str, entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (ENTRY, entry),
        ("pkg/__init__.py", initializer),
        ("pkg/helper.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_ADAPTER_EDGES)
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

#[test]
fn python_builtin_imports_with_unknown_fromlists_or_levels_are_gaps() {
    let cases = [
        (
            "__import__('pkg', fromlist=dynamic_list)\n",
            vec!["pkg/__init__.py"],
            "dynamic import of pkg with a non-literal fromlist: __import__",
        ),
        (
            "__import__('pkg', level=depth)\n",
            vec![],
            "dynamic import of pkg with a non-literal level: __import__",
        ),
        (
            "__import__('pkg', None, None, [], -1)\n",
            vec![],
            "dynamic import of pkg with a non-literal level: __import__",
        ),
    ];
    for (entry, expected, reason) in cases {
        let result = analyze_fromlist("", entry);

        assert_eq!(
            loaded_files(&result),
            expected.into_iter().map(ToOwned::to_owned).collect(),
            "{entry}"
        );
        assert_eq!(result.gaps, BTreeSet::from([gap(ENTRY, reason)]), "{entry}");
    }
}
