use crate::{
    python_dynamic_import_tests::{ENTRY, PLUGIN, analyze, loaded_files},
    tests::gap,
};
use std::collections::BTreeSet;

pub(crate) fn assert_loads_plugin(entries: &[&str]) {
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

pub(crate) fn assert_rebound_gap(entries: &[(&str, &str)]) {
    for (entry, callee) in entries {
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

#[test]
fn python_parenthesized_and_unpacked_loader_targets_keep_their_loader() {
    assert_loads_plugin(&[
        "from importlib import import_module\n(load) = import_module\nload('plugin')\n",
        "from importlib import import_module\n((load)) = (import_module)\nload('plugin')\n",
        "from importlib import import_module\nload, = (import_module,)\nload('plugin')\n",
        "from importlib import import_module\n[load] = [import_module]\nload('plugin')\n",
        "from importlib import import_module\na, load = print, import_module\nload('plugin')\na('other')\n",
        "from importlib import import_module\n(a, (load, b)) = print, (import_module, len)\nload('plugin')\n",
        "from importlib import import_module as load\nload, other = load, print\nload('plugin')\n",
    ]);
}

#[test]
fn python_unpacked_loader_targets_without_positional_values_are_gaps() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module\nload, *rest = [import_module, print]\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nload, other = pair(import_module)\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nload, = (import_module)\nload('plugin')\n",
            "load",
        ),
    ]);
}

#[test]
fn python_unpacked_targets_without_loader_values_are_unrelated() {
    let entries = [
        "from importlib import import_module as load\nload, other = print, len\nload('plugin')\n",
        "from importlib import import_module as load\nload, *rest = values\nload('plugin')\n",
        "from importlib import import_module as load\nload, other = import_module_pair()\nload('plugin')\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_module_level_deletion_restores_the_builtin_import() {
    assert_loads_plugin(&[
        "__import__ = print\ndel __import__\n__import__('plugin')\n",
        "__import__ = print\ndel (__import__)\n__import__('plugin')\n",
        "from importlib import *\nimport_module('plugin')\n",
        "import_module = print\nfrom importlib import *\nimport_module('plugin')\n",
    ]);
}

#[test]
fn python_conditionally_restored_builtin_imports_are_gaps() {
    assert_rebound_gap(&[
        (
            "__import__ = print\nif cond:\n    del __import__\n__import__('plugin')\n",
            "__import__",
        ),
        (
            "__import__ = print\ntry:\n    pass\nexcept Exception as __import__:\n    pass\n__import__('plugin')\n",
            "__import__",
        ),
        (
            "from importlib import import_module\nif cond:\n    from importlib import *\nimport_module = print\nif cond:\n    from importlib import *\nimport_module('plugin')\n",
            "import_module",
        ),
    ]);
}

#[test]
fn python_targets_bound_from_loader_sources_are_gaps() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module\nfor load in [import_module]:\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nasync for load in loaders(import_module):\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nfor load in [import_module]:\n    pass\nload('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nwith open('x') as f, wrap(import_module) as load:\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nmatch import_module:\n    case load:\n        load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\n[load('plugin') for load in [import_module]]\n",
            "load",
        ),
        (
            "import importlib\n[m.import_module('plugin') for m in [importlib]]\n",
            "m.import_module",
        ),
    ]);
}

#[test]
fn python_targets_bound_from_unrelated_sources_are_unrelated() {
    let entries = [
        "from importlib import import_module\nfor load in [print]:\n    load('plugin')\n",
        "from importlib import import_module\nwith wrap(import_module) as f, open('x') as load:\n    load('plugin')\n",
        "from importlib import import_module\nmatch print:\n    case load:\n        load('plugin')\n",
        "from importlib import import_module\n[import_module('plugin') for import_module in [print]]\n",
        "import importlib\n[m.other('plugin') for m in [importlib]]\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_reassigned_loader_attributes_stop_loading() {
    let entries = [
        "import importlib\nimportlib.import_module = print\nimportlib.import_module('plugin')\n",
        "import builtins\nbuiltins.__import__ = print\nbuiltins.__import__('plugin')\n__import__('plugin')\n",
        "import importlib\nimportlib.import_module: object = print\nimportlib.import_module('plugin')\n",
        "import importlib\nload = importlib.import_module = print\nimportlib.import_module('plugin')\n",
        "import importlib\na, importlib.import_module = 1, print\nimportlib.import_module('plugin')\n",
        "import importlib\ndel importlib.import_module\nimportlib.import_module('plugin')\n",
        "import importlib as m\nm.import_module = print\nfrom importlib import import_module\nimport_module('plugin')\n",
        "import builtins\nbuiltins.__import__ = print\nload = __import__\nload('plugin')\n",
        "import importlib\nimportlib.import_module = print\ndef f():\n    importlib.import_module('plugin')\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_loader_attributes_after_restoring_writes_still_load() {
    assert_loads_plugin(&[
        "import importlib\nkeep = importlib.import_module\nimportlib.import_module = print\nimportlib.import_module = keep\nimportlib.import_module('plugin')\n",
        "import builtins\n__import__ = print\nbuiltins.__import__ = __import__\ndel __import__\nbuiltins.__import__('os')\nimport importlib\nimportlib.import_module('plugin')\n",
    ]);
}

#[test]
fn python_possibly_reassigned_loader_attributes_are_gaps() {
    assert_rebound_gap(&[
        (
            "import importlib\nif cond:\n    importlib.import_module = print\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "import builtins\nif cond:\n    builtins.__import__ = print\n__import__('plugin')\n",
            "__import__",
        ),
        (
            "import importlib\ndef patch():\n    importlib.import_module = print\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "import importlib\ndef load():\n    importlib.import_module('plugin')\nimportlib.import_module = print\n",
            "importlib.import_module",
        ),
        (
            "import importlib\n(importlib.import_module, other) = pair()\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
    ]);
}

#[test]
fn python_parameters_defaulting_to_loaders_are_gaps() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module\ndef run(load=import_module):\n    load('plugin')\nrun()\n",
            "load",
        ),
        (
            "from importlib import import_module\ndef run(load: object = import_module):\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\ndef run(*, other=1, load=(import_module)):\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nf = lambda load=import_module: load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nf = lambda other=print, load=import_module: load('plugin')\n",
            "load",
        ),
    ]);
}

#[test]
fn python_parameters_without_loader_defaults_are_unrelated() {
    let entries = [
        "from importlib import import_module\ndef run(load=print):\n    load('plugin')\n",
        "from importlib import import_module\ndef run(load, other=import_module):\n    load('plugin')\n",
        "from importlib import import_module\nf = lambda import_module: import_module('plugin')\n",
        "from importlib import import_module\nf = lambda load=print: load('plugin')\n",
        "from importlib import import_module\nf = lambda load=print, other=import_module: load('plugin')\n",
    ];
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_unknown_wildcard_imports_make_loader_bindings_gaps() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module\nfrom helpers import *\nimport_module('plugin')\n",
            "import_module",
        ),
        (
            "from helpers import *\n__import__('plugin')\n",
            "__import__",
        ),
        (
            "import importlib\nfrom helpers import *\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "from importlib import import_module as load\nif cond:\n    from helpers import *\nload('plugin')\n",
            "load",
        ),
    ]);
}

#[test]
fn python_importlib_wildcard_import_still_loads() {
    assert_loads_plugin(&[
        "from importlib import *\nimport_module('plugin')\n",
        "from importlib import *\n__import__('plugin')\n",
    ]);
}

#[test]
fn python_importlib_builtin_import_loads_like_the_builtin() {
    assert_loads_plugin(&[
        "from importlib import __import__ as load\nload('plugin')\n",
        "from importlib import __import__\n__import__('plugin')\n",
        "import importlib\nimportlib.__import__('plugin')\n",
        "import importlib as il\nil.__import__('plugin')\n",
        "import importlib\nload = importlib.__import__\nload('plugin')\n",
        "import importlib\nimportlib.__import__ = print\n__import__('plugin')\n",
        "import builtins, importlib\nbuiltins.__import__ = print\nimportlib.__import__('plugin')\n",
    ]);
}

#[test]
fn python_rebound_importlib_builtin_import_stops_loading() {
    assert_unrelated(&[
        "import importlib\nimportlib.__import__ = print\nimportlib.__import__('plugin')\n",
        "import importlib\nimportlib.__import__ = print\nfrom importlib import __import__ as load\nload('plugin')\n",
        "import importlib\nimportlib.__import__ = print\nfrom importlib import *\n__import__('plugin')\n",
    ]);
    assert_rebound_gap(&[
        (
            "import importlib\nif cond:\n    importlib.__import__ = print\nimportlib.__import__('plugin')\n",
            "importlib.__import__",
        ),
        (
            "import importlib\ndef reset():\n    importlib.__import__ = print\nreset()\nimportlib.__import__('plugin')\n",
            "importlib.__import__",
        ),
    ]);
}

pub(crate) fn assert_unrelated(entries: &[&str]) {
    for entry in entries {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_destructured_context_manager_targets_rebind_loaders() {
    assert_unrelated(&[
        "from importlib import import_module as load\nwith nullcontext((print,)) as (load,):\n    load('plugin')\n",
        "from importlib import import_module as load\nwith (nullcontext((print,)) as (load,), nullcontext(1) as x):\n    load('plugin')\n",
        "from importlib import import_module as load\nasync with ctx() as [a, load]:\n    load('plugin')\n",
        "from importlib import import_module as load\nwith ctx() as a, other() as (b, (c, load)):\n    load('plugin')\n",
        "load = __import__\nwith nullcontext(print) as load, nullcontext(load('plugin')):\n    pass\n",
    ]);
    assert_rebound_gap(&[
        (
            "from importlib import import_module\nwith nullcontext((import_module,)) as (load,):\n    load('plugin')\n",
            "load",
        ),
        (
            "from importlib import import_module\nwith (open('x') as f, wrap(import_module) as [a, load],):\n    load('plugin')\n",
            "load",
        ),
        (
            "import importlib\nwith ctx(importlib.import_module) as importlib.import_module:\n    importlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "load = print\nwith nullcontext(__import__) as load, nullcontext(load('plugin')):\n    pass\n",
            "load",
        ),
        (
            "load = print\nwith (nullcontext(__import__) as load, nullcontext(load('plugin'))):\n    pass\n",
            "load",
        ),
        (
            "async def main():\n    load = print\n    async with nullcontext(__import__) as load, nullcontext(load('plugin')):\n        pass\n",
            "load",
        ),
    ]);
}

#[test]
fn python_parenthesized_loader_callees_load() {
    assert_loads_plugin(&[
        "(__import__)('plugin')\n",
        "((__import__))('plugin')\n",
        "import importlib\n(importlib.import_module)('plugin')\n",
        "import importlib\n(importlib).import_module('plugin')\n",
        "import importlib\n((importlib).import_module)('plugin')\n",
        "import builtins\n(builtins.__import__)('plugin')\n",
        "import builtins\n(builtins).__import__('plugin')\n",
        "from importlib import import_module as load\n(load)('plugin')\n",
        "from importlib import import_module as load\n((load))('plugin')\n",
        "from importlib import import_module as load\nreturn_value = not (load)('plugin')\n",
    ]);
}

#[test]
fn python_parenthesized_uncertain_loader_callees_are_gaps() {
    assert_rebound_gap(&[(
        "from importlib import import_module as load\nif cond:\n    load = print\n(load)('plugin')\n",
        "load",
    )]);
}

#[test]
fn python_parenthesized_expressions_that_are_not_loader_callees_do_not_load() {
    assert_unrelated(&[
        "from importlib import import_module\nf = lambda import_module: (import_module)('plugin')\n",
        "from importlib import import_module\nf = lambda load: (load)('plugin')\n",
        "from importlib import import_module\n(import_module)\n",
        "from importlib import import_module\nwrap(import_module)\n",
        "import importlib\n(a.importlib).import_module('plugin')\n",
    ]);
    let tuple =
        analyze("from importlib import import_module\n(import_module, print)[0]('plugin')\n");

    assert!(loaded_files(&tuple).is_empty());
}

#[test]
fn python_lambda_free_loader_names_follow_the_enclosing_binding_when_called() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module\nload = print\nf = lambda: load('plugin')\nload = import_module\nf()\n",
            "load",
        ),
        (
            "from importlib import import_module\nload = import_module\nf = lambda: load('plugin')\nload = print\n",
            "load",
        ),
        (
            "from importlib import import_module\ndef run():\n    load = print\n    f = lambda: load('plugin')\n    load = import_module\n    f()\n",
            "load",
        ),
    ]);
    assert_unrelated(&[
        "from importlib import import_module\nclass C:\n    load = import_module\n    f = lambda: load('plugin')\n",
    ]);
    assert_loads_plugin(&[
        "from importlib import import_module\nload = import_module\nf = lambda: load('plugin')\n",
    ]);
}

#[test]
fn python_loaders_assigned_through_global_or_nonlocal_declarations_are_gaps() {
    assert_rebound_gap(&[
        (
            "load = print\ndef initialize():\n    global load\n    load = __import__\ninitialize()\nload('plugin')\n",
            "load",
        ),
        (
            "def initialize():\n    global load\n    load = __import__\ninitialize()\nload('plugin')\n",
            "load",
        ),
        (
            "def outer():\n    load = print\n    def inner():\n        nonlocal load\n        load = __import__\n    inner()\n    load('plugin')\n",
            "load",
        ),
        (
            "def outer():\n    load = print\n    def inner():\n        nonlocal load\n        if cond:\n            load = __import__\n    def call():\n        load('plugin')\n",
            "load",
        ),
        (
            "def reset():\n    global __import__\n    __import__ = print\n__import__('plugin')\n",
            "__import__",
        ),
    ]);
}

#[test]
fn python_unrelated_writes_through_global_or_nonlocal_declarations_stay_unrelated() {
    assert_unrelated(&[
        "load = print\ndef f():\n    global load\n    load = len\nload('plugin')\n",
        "def outer():\n    load = print\n    def inner():\n        nonlocal load\n        load = len\n    load('plugin')\n",
        "x = 1\ndef f():\n    global x\n    x = 2\nx('plugin')\n",
    ]);
}

#[test]
fn python_generator_body_loader_names_follow_the_enclosing_binding_when_iterated() {
    assert_rebound_gap(&[
        (
            "load = print\npending = (load('plugin') for _ in [1])\nload = __import__\nlist(pending)\n",
            "load",
        ),
        (
            "load = __import__\npending = (load('plugin') for _ in [1])\nload = print\nlist(pending)\n",
            "load",
        ),
        (
            "load = print\npending = iter(load('plugin') for _ in [1])\nload = __import__\nlist(pending)\n",
            "load",
        ),
        (
            "load = print\npending = (x for x in [1] if load('plugin'))\nload = __import__\nlist(pending)\n",
            "load",
        ),
        (
            "load = print\npending = (y for x in [1] for y in load('plugin'))\nload = __import__\nlist(pending)\n",
            "load",
        ),
        (
            "def run():\n    load = print\n    pending = (load('plugin') for _ in [1])\n    load = __import__\n    list(pending)\n",
            "load",
        ),
    ]);
    assert_loads_plugin(&[
        "load = __import__\npending = (load('plugin') for _ in [1])\nlist(pending)\n",
        "load = __import__\npending = iter(load('plugin') for _ in [1])\nlist(pending)\n",
        "load = __import__\npending = (x for x in [load('plugin')])\nload = print\nlist(pending)\n",
        "load = __import__\nloaded = [load('plugin') for _ in [1]]\nload = print\n",
        "load = __import__\nloaded = {load('plugin') for _ in [1]}\nload = print\n",
        "load = __import__\nclass C:\n    load = print\n    pending = (load('plugin') for _ in [1])\nlist(C.pending)\n",
    ]);
    assert_unrelated(&[
        "load = __import__\npending = (load('plugin') for load in [print])\nlist(pending)\n",
        "load = print\nclass C:\n    load = __import__\n    pending = (load('plugin') for _ in [1])\n",
    ]);
}

#[test]
fn python_parenthesized_loader_attribute_receivers_are_written() {
    assert_unrelated(&[
        "import importlib\n(importlib).import_module = print\nimportlib.import_module('plugin')\n",
        "import importlib\n((importlib).import_module) = print\nimportlib.import_module('plugin')\n",
        "import importlib\n((importlib)).import_module = print\nimportlib.import_module('plugin')\n",
        "import importlib\n((importlib).import_module, x) = print, 1\nimportlib.import_module('plugin')\n",
        "import importlib\n(importlib).import_module: object = print\nimportlib.import_module('plugin')\n",
        "import importlib\ndel (importlib).import_module\nimportlib.import_module('plugin')\n",
        "import importlib\ndel ((importlib).import_module)\nimportlib.import_module('plugin')\n",
        "import importlib\ndel x, (importlib).import_module\nimportlib.import_module('plugin')\n",
        "import builtins\n(builtins).__import__ = print\n__import__('plugin')\n",
    ]);
    assert_rebound_gap(&[
        (
            "import importlib\nfor (importlib).import_module in [print]:\n    pass\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "import importlib\nwith ctx() as ((importlib).import_module, x):\n    pass\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
        (
            "import importlib\n(importlib).import_module, *rest = values\nimportlib.import_module('plugin')\n",
            "importlib.import_module",
        ),
    ]);
    assert_loads_plugin(&[
        "import importlib.util\n((importlib).util).spec_from_file_location = print\nimportlib.import_module('plugin')\n",
        "import importlib.util\n(importlib).util.spec_from_file_location = print\nimportlib.import_module('plugin')\n",
    ]);
}

#[test]
fn python_escaped_loader_literals_are_decoded_or_gaps() {
    assert_loads_plugin(&[
        "import importlib\nimportlib.import_module('plug\\x69n')\n",
        "import importlib\nimportlib.import_module('plu' 'gin')\n",
        "__import__(R'plugin')\n",
        "__import__('plugin', None, None, ['\\x2a'])\n",
    ]);
    for entry in [
        "import importlib\nimportlib.import_module('plug\\N{LATIN SMALL LETTER I}n')\n",
        "import importlib\nimportlib.import_module(r'plug\\x69n')\n",
        "__import__(b'plugin')\n",
    ] {
        let result = analyze(entry);

        assert!(loaded_files(&result).is_empty(), "{entry}");
        assert!(!result.gaps.is_empty(), "{entry}");
    }
}
