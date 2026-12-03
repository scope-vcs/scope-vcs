use crate::python_loader_binding_tests::{
    assert_loads_plugin, assert_rebound_gap, assert_unrelated,
};

#[test]
fn python_lambda_local_walrus_loader_bindings_are_gaps() {
    assert_rebound_gap(&[
        (
            "(lambda: ((load := __import__), load('plugin')))()\n",
            "load",
        ),
        (
            "import importlib\n(lambda: ((load := importlib.import_module), load('plugin')))()\n",
            "load",
        ),
    ]);
    assert_unrelated(&["(lambda: ((load := print), load('plugin')))()\n"]);
}

#[test]
fn python_deferred_loader_calls_see_bindings_restored_before_scope_exit() {
    assert_rebound_gap(&[
        (
            "load = print\ndef run():\n    load('plugin')\nload = __import__\nrun()\nload = print\n",
            "load",
        ),
        (
            "load = print\nrun = lambda: load('plugin')\nload = __import__\nrun()\nload = print\n",
            "load",
        ),
        (
            "load = print\npending = (load('plugin') for _ in [1])\nload = __import__\nlist(pending)\nload = print\n",
            "load",
        ),
        (
            "load = print\ndef run():\n    load('plugin')\nif cond:\n    load = __import__\n    run()\nload = print\n",
            "load",
        ),
        (
            "def outer():\n    load = print\n    def run():\n        load('plugin')\n    load = __import__\n    run()\n    load = print\n",
            "load",
        ),
        (
            "load = print\ndef rebind():\n    global load\n    load = __import__\nload = print\ndef run():\n    load('plugin')\nrebind()\nrun()\nload = print\n",
            "load",
        ),
    ]);
}

#[test]
fn python_deferred_loader_calls_see_attributes_restored_before_scope_exit() {
    assert_rebound_gap(&[
        (
            "import importlib\nreal = importlib.import_module\ndef run():\n    importlib.import_module('plugin')\nimportlib.import_module = print\nrun()\nimportlib.import_module = real\n",
            "importlib.import_module",
        ),
        (
            "import importlib\nreal = importlib.import_module\nimportlib.import_module = print\ndef run():\n    importlib.import_module('plugin')\nimportlib.import_module = real\nrun()\nimportlib.import_module = print\n",
            "importlib.import_module",
        ),
        (
            "import builtins\nreal = builtins.__import__\nbuiltins.__import__ = print\ndef run():\n    __import__('plugin')\nbuiltins.__import__ = real\nrun()\nbuiltins.__import__ = print\n",
            "__import__",
        ),
    ]);
}

#[test]
fn python_deferred_loader_calls_without_later_rebinding_keep_their_precision() {
    assert_loads_plugin(&[
        "import importlib\nload = importlib.import_module\ndef run():\n    load('plugin')\n",
        "import importlib\nload = importlib.import_module\nrun = lambda: load('plugin')\n",
        "import importlib\ndef run():\n    importlib.import_module('plugin')\nrun()\n",
    ]);
    assert_unrelated(&[
        "load = __import__\nload = print\ndef run():\n    load('plugin')\n",
        "load = __import__\nload = print\nrun = lambda: load('plugin')\nrun()\n",
        "load = __import__\nload = print\npending = (load('plugin') for _ in [1])\nlist(pending)\n",
        "load = print\ndef run():\n    load('plugin')\ndef other():\n    load = __import__\nrun()\n",
    ]);
}
