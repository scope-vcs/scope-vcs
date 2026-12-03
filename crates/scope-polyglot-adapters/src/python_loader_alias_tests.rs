use crate::python_loader_binding_tests::{
    assert_loads_plugin, assert_rebound_gap, assert_unrelated,
};

#[test]
fn python_function_defaults_capture_the_loader_before_the_function_rebinds_its_name() {
    assert_rebound_gap(&[
        (
            "from importlib import import_module as load\ndef load(loader=load):\n    loader('plugin')\nload()\n",
            "loader",
        ),
        (
            "from importlib import import_module as load\nasync def load(loader=load):\n    loader('plugin')\n",
            "loader",
        ),
        (
            "load = __import__\nload = lambda loader=load: loader('plugin')\n",
            "loader",
        ),
    ]);
    assert_unrelated(&[
        "from importlib import import_module as load\ndef load(loader=load):\n    load('plugin')\nload()\n",
    ]);
}

#[test]
fn python_deferred_aliases_of_never_rebound_bindings_keep_their_precision() {
    assert_loads_plugin(&[
        "import importlib\nload = importlib.import_module\ndef run():\n    alias = load\n    alias('plugin')\n",
        "import importlib\nload = importlib.import_module\ndef run():\n    a = load\n    b = a\n    b('plugin')\nrun()\n",
        "import importlib as il\ndef run():\n    m = il\n    m.import_module('plugin')\nrun()\n",
        "import importlib\ndef run():\n    alias = importlib.import_module\n    alias('plugin')\nrun()\n",
    ]);
    assert_unrelated(&[
        "load = print\ndef run():\n    alias = load\n    alias('plugin')\n",
        "load = print\ndef run():\n    a = load\n    b = a\n    b('plugin')\nrun()\n",
        "load = print\ndef run():\n    def inner(fn=load):\n        fn('plugin')\n    inner()\nrun()\n",
        "load = print\nf = lambda: ((alias := load), alias('plugin'))\nf()\n",
        "load = print\nf = lambda alias=load: alias('plugin')\nload = __import__\nf()\n",
        "load = print\ndef run():\n    alias = load\n    alias = print\n    alias('plugin')\nload = __import__\nrun()\n",
    ]);
}

#[test]
fn python_deferred_aliases_of_later_rebound_bindings_are_gaps() {
    assert_rebound_gap(&[
        (
            "load = print\ndef run():\n    alias = load\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    a = load\n    b = a\n    b('plugin')\nload = __import__\nrun()\n",
            "b",
        ),
        (
            "import importlib as il\ndef run():\n    m = il\n    m.import_module('plugin')\nil = object()\nrun()\n",
            "m.import_module",
        ),
        (
            "import importlib\ndef run():\n    alias = importlib.import_module\n    alias('plugin')\nimportlib.import_module = print\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    def inner(fn=load):\n        fn('plugin')\n    inner()\nload = __import__\nrun()\n",
            "fn",
        ),
        (
            "load = print\nf = lambda: ((alias := load), alias('plugin'))\nload = __import__\nf()\n",
            "alias",
        ),
        (
            "load = print\nf = lambda: ((a := load), (b := a), b('plugin'))\nload = __import__\nf()\n",
            "b",
        ),
        (
            "load = print\npending = ((alias := load) and alias('plugin') for _ in [1])\nload = __import__\nlist(pending)\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    if (alias := load):\n        alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
    ]);
}

#[test]
fn python_deferred_aliases_through_unpacking_and_branches_are_gaps() {
    assert_rebound_gap(&[
        (
            "load = print\ndef run():\n    alias, other = load, 1\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    alias, *rest = load, 1\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    alias = print\n    if cond:\n        alias = load\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    for alias in [load]:\n        alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    alias: object = load\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "load = print\ndef run():\n    alias = load\n    def inner():\n        alias('plugin')\n    inner()\nload = __import__\nrun()\n",
            "alias",
        ),
    ]);
}

#[test]
fn python_opaque_deferred_aliases_of_initially_unbound_loaders_are_gaps() {
    assert_rebound_gap(&[
        (
            "def run():\n    alias = load or print\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    alias = load if flag else print\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    alias = (load, print)[0]\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    alias = il.import_module or print\n    alias('plugin')\nimport importlib as il\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    global alias\n    alias = load or print\n    alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    for alias in (load, print):\n        alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def run():\n    with wrap(load) as alias:\n        alias('plugin')\nload = __import__\nrun()\n",
            "alias",
        ),
        (
            "def outer():\n    def inner():\n        alias = load or print\n        alias('plugin')\n    load = __import__\n    inner()\nouter()\n",
            "alias",
        ),
    ]);
    assert_unrelated(&[
        "def run():\n    alias = other or print\n    alias('plugin')\nother = len\nrun()\n",
        "def run():\n    alias = unknown or print\n    alias('plugin')\nunknown = len\n",
        "def run():\n    alias = print or len\n    alias('plugin')\nrun()\n",
        "def run():\n    alias = il.import_module or print\n    alias('plugin')\nil = object()\nrun()\n",
    ]);
}
