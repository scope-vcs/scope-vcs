use crate::{tests::*, *};
use std::collections::BTreeSet;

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
    analyze_python(&files, &tracked, MAX_ADAPTER_EDGES)
}

pub(crate) fn loaded_files(result: &AdapterResult) -> BTreeSet<String> {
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
fn python_loader_calls_follow_the_binding_in_effect_at_the_call() {
    let cases = [
        (
            "from importlib import import_module as load; load = print; load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\ndef f(load):\n    load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nclass load:\n    pass\nload('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\ndel load\nload('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nimport json as load\nload('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nfor load in loaders:\n    load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\ndef f():\n    if cond:\n        load = print\n    load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nother = load = print\nload('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nload = print\nload('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nload = (lambda load: load)(print)\nload('plugin')\n",
            vec![],
        ),
        (
            "import importlib as il\nload = il.reload if cond else print\nload('plugin')\n",
            vec![],
        ),
        (
            "def __import__(name):\n    return name\n__import__('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch print:\n    case load:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case [load]:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case Point(x=load):\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case {'k': load}:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case [*load]:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case {**load}:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case 1 | 2 as load:\n        load('plugin')\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch print:\n    case load if load('plugin'):\n        pass\n",
            vec![],
        ),
        (
            "from importlib import import_module as load\nmatch value:\n    case Mod.load:\n        load('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "from importlib import import_module as load\ndef f(load):\n    pass\nload('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "load = print\nfrom importlib import import_module as load\nload('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "import importlib\nload = importlib.import_module\nload('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "def run():\n    load('plugin')\nfrom importlib import import_module as load\n",
            vec![PLUGIN],
        ),
        (
            "if cond:\n    from importlib import import_module as load\nelse:\n    from importlib import import_module as load\nload('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "from importlib import import_module as load\ncallback = lambda: (load := print)\nload('plugin')\n",
            vec![PLUGIN],
        ),
        (
            "from importlib import import_module\nif (load := import_module):\n    load('plugin')\n",
            vec![PLUGIN],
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
fn python_loader_calls_through_possibly_rebound_bindings_are_gaps() {
    let cases = [
        (
            "from importlib import import_module as load\nmatch print:\n    case load:\n        pass\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nif cond:\n    load = print\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nif cond: del load\nload('plugin')\n",
            "load",
        ),
        (
            "import importlib as il\ntry:\n    il = None\nexcept Exception:\n    pass\nil.import_module('plugin')\n",
            "il.import_module",
        ),
        (
            "from importlib import import_module as load\ndef run():\n    load('plugin')\nload = print\n",
            "load",
        ),
        (
            "from importlib import import_module as load\ndef reset():\n    global load\n    load = print\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nif cond:\n    print(load := print)\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\n(load := print) and load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nif False and (load := print): pass\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nif (load := print):\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nload = load if True else print\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module as load\nload = cond and load or print\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nf = (import_module, print)[i]\nf('plugin')\n",
            "f",
        ),
        (
            "import importlib as il\nf = il.import_module if cond else print\nf('plugin')\n",
            "f",
        ),
        (
            "from importlib import import_module\nload: object = import_module if True else print\nload('plugin')\n",
            "load",
        ),
    ];
    for (entry, callee) in cases {
        let result = analyze(entry);

        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                ENTRY,
                &format!(
                    "dynamic import through a loader binding that may have been rebound: {callee}"
                ),
            )]),
            "{entry}"
        );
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

const PACKAGE_MAIN: &str = "pkg/__main__.py";

fn analyze_package_main(entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (PACKAGE_MAIN, entry),
        ("pkg/__init__.py", ""),
        ("pkg/helper.py", ""),
        ("other/__init__.py", ""),
        ("other/helper.py", ""),
    ]);
    analyze_python(&files, &tracked, MAX_ADAPTER_EDGES)
}

fn package_main_files(result: &AdapterResult) -> BTreeSet<&str> {
    result
        .edges
        .iter()
        .filter(|edge| edge.source_key == PACKAGE_MAIN && edge.target_kind == AdapterNodeKind::File)
        .map(|edge| edge.target_key.as_str())
        .collect()
}

#[test]
fn python_relative_builtin_imports_resolve_against_the_supplied_globals_package() {
    let other = BTreeSet::from(["pkg/__init__.py", "other/__init__.py", "other/helper.py"]);
    let own = BTreeSet::from(["pkg/__init__.py", "pkg/helper.py"]);
    let cases = [
        (
            "__import__('helper', {'__package__': 'other'}, fromlist=['x'], level=1)\n",
            &other,
        ),
        (
            "__import__('helper', globals={'__package__': None, '__name__': 'other.mod'}, fromlist=['x'], level=1)\n",
            &other,
        ),
        (
            "__import__('helper', {'__name__': 'other', '__path__': []}, None, ['x'], 1)\n",
            &other,
        ),
        (
            "__import__('helper', globals(), fromlist=['x'], level=1)\n",
            &own,
        ),
        (
            "__import__('helper', globals(), locals(), ['x'], 1)\n",
            &own,
        ),
    ];
    for (entry, expected) in cases {
        let result = analyze_package_main(entry);

        assert_eq!(&package_main_files(&result), expected, "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_relative_builtin_imports_with_unknown_globals_report_gaps() {
    let entries = [
        "__import__('helper', custom_globals, fromlist=['x'], level=1)\n",
        "__import__('helper', {**custom_globals}, fromlist=['x'], level=1)\n",
        "__import__('helper', {'__package__': package_name}, fromlist=['x'], level=1)\n",
        "__import__('helper', {'__package__': ''}, fromlist=['x'], level=1)\n",
        "__import__('helper', {'__name__': 'other'}, fromlist=['x'], level=1)\n",
        "__import__('helper', {'__spec__': spec, '__name__': 'other.mod'}, fromlist=['x'], level=1)\n",
    ];
    let too_deep = "__import__('helper', {'__package__': 'other'}, fromlist=['x'], level=2)\n";
    let gaps = entries
        .into_iter()
        .map(|entry| (entry, ".helper"))
        .chain([(too_deep, "..helper")]);
    for (entry, module) in gaps {
        let result = analyze_package_main(entry);

        assert_eq!(
            package_main_files(&result),
            BTreeSet::from(["pkg/__init__.py"]),
            "{entry}"
        );
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                PACKAGE_MAIN,
                &format!(
                    "dynamic relative import {module} with globals whose package does not statically resolve: __import__"
                ),
            )]),
            "{entry}"
        );
    }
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
fn python_loader_names_bound_by_lambdas_and_comprehensions_shadow_the_enclosing_loader() {
    let entries = [
        "from importlib import import_module\nf = lambda import_module: import_module('plugin'); f(print)\n",
        "from importlib import import_module\nf = lambda *import_module: import_module('plugin')\n",
        "from importlib import import_module\nf = lambda a, /, b=1, **import_module: import_module('plugin')\n",
        "from importlib import import_module\nf = lambda load=lambda: 0, import_module=print: import_module('plugin')\n",
        "from importlib import import_module\n[import_module('plugin') for import_module in [print]]\n",
        "from importlib import import_module\nx = {k: import_module('plugin') for k, import_module in pairs}\n",
        "from importlib import import_module\nlist(import_module('plugin') for _ in [1] for import_module in [print])\n",
        "from importlib import import_module as load\nf = lambda: ((load := print), load('plugin'))\nf()\n",
        "from importlib import import_module as load\nf = lambda: (load('plugin'), (load := print))\nf()\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_loader_calls_evaluated_in_the_enclosing_scope_of_lambdas_and_comprehensions_resolve() {
    let entries = [
        "from importlib import import_module\nf = lambda x=import_module('plugin'): x\n",
        "from importlib import import_module\nf = (lambda import_module: 0, import_module('plugin'))\n",
        "from importlib import import_module\n[x for import_module in import_module('plugin')]\n",
        "from importlib import import_module\n[import_module for _ in [1]] + [import_module('plugin')]\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert_eq!(
            loaded_files(&result),
            BTreeSet::from([PLUGIN.to_owned()]),
            "{entry}"
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_annotated_loader_bindings_keep_their_loader() {
    let entries = [
        "from importlib import import_module\nload: object = import_module\nload('plugin')\n",
        "from importlib import import_module as load\nload: object\nload('plugin')\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert_eq!(
            loaded_files(&result),
            BTreeSet::from([PLUGIN.to_owned()]),
            "{entry}"
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_comments_inside_formatted_replacement_fields_do_not_close_the_field() {
    let entries = [
        "value = f\"\"\"{\n# }\n__import__('plugin')\n}\"\"\"\n",
        "value = f\"\"\"{\n# :\n__import__('plugin')\n}\"\"\"\n",
        "value = f\"\"\"{\n# \"\n__import__('plugin')\n}\"\"\"\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert_eq!(
            loaded_files(&result),
            BTreeSet::from([PLUGIN.to_owned()]),
            "{entry}"
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}
