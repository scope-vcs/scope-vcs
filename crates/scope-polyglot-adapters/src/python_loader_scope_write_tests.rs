use crate::python_loader_binding_tests::{
    assert_loads_plugin, assert_rebound_gap, assert_unrelated,
};

#[test]
fn python_aliases_written_through_global_or_nonlocal_declarations_follow_their_sources() {
    assert_rebound_gap(&[
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    alias = load\nload = __import__\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "def outer():\n    load = print\n    alias = print\n    def initialize():\n        nonlocal alias\n        alias = load\n    load = __import__\n    initialize()\n    alias('plugin')\nouter()\n",
            "alias",
        ),
        (
            "load = __import__\nalias = print\ndef initialize():\n    global alias\n    alias = load\nload = print\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    alias = load\ninitialize()\nalias('plugin')\nload = __import__\n",
            "alias",
        ),
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    alias = other = load\nload = __import__\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    alias, other = load, 1\nload = __import__\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    if (alias := load):\n        pass\nload = __import__\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "il = object()\nalias = print\ndef initialize():\n    global alias\n    alias = il.import_module\nimport importlib as il\ninitialize()\nalias('plugin')\n",
            "alias",
        ),
        (
            "load = print\nalias = print\ndef initialize():\n    global alias\n    alias = load\ndef use():\n    alias('plugin')\nload = __import__\ninitialize()\nuse()\n",
            "alias",
        ),
        (
            "def use():\n    alias('plugin')\nload = print\nalias = print\ndef initialize():\n    global alias\n    alias = load\nload = __import__\ninitialize()\nuse()\n",
            "alias",
        ),
    ]);
    assert_unrelated(&[
        "load = print\nalias = print\ndef initialize():\n    global alias\n    alias = load\ninitialize()\nalias('plugin')\n",
        "def outer():\n    load = print\n    alias = print\n    def initialize():\n        nonlocal alias\n        alias = load\n    initialize()\n    alias('plugin')\nouter()\n",
        "import importlib\nalias = print\ndef initialize():\n    global alias\n    alias = importlib.reload\ninitialize()\nalias('plugin')\n",
    ]);
}

#[test]
fn python_global_attribute_aliases_of_loaders_are_gaps() {
    assert_rebound_gap(&[(
        "import importlib\nalias = print\ndef initialize():\n    global alias\n    alias = importlib.import_module\ninitialize()\nalias('plugin')\n",
        "alias",
    )]);
}

#[test]
fn python_eager_comprehension_bodies_in_class_bodies_skip_class_bindings() {
    assert_loads_plugin(&[
        "load = __import__\nclass C:\n    load = print\n    modules = [load('plugin') for _ in [1]]\n",
        "load = __import__\nclass C:\n    load = print\n    modules = {load('plugin') for _ in [1]}\n",
        "load = __import__\nclass C:\n    load = print\n    modules = {k: load('plugin') for k in [1]}\n",
        "load = __import__\nclass C:\n    load = print\n    modules = [[load('plugin') for _ in [1]] for _ in [1]]\n",
        "def outer():\n    load = __import__\n    class C:\n        load = print\n        modules = [load('plugin') for _ in [1]]\nouter()\n",
    ]);
    assert_unrelated(&[
        "load = __import__\nclass C:\n    load = print\n    modules = [x for x in [load('plugin')]]\n",
        "load = print\nclass C:\n    load = __import__\n    modules = [load('plugin') for _ in [1]]\n",
    ]);
}

#[test]
fn python_closure_reads_bind_to_enclosing_function_locals_assigned_later() {
    assert_loads_plugin(&[
        "load = print\ndef outer():\n    def inner():\n        nonlocal load\n        load('plugin')\n    load = __import__\n    inner()\nouter()\n",
        "load = print\ndef outer():\n    def inner():\n        load('plugin')\n    load = __import__\n    inner()\nouter()\n",
        "load = print\ndef outer():\n    def inner():\n        load('plugin')\n    from importlib import import_module as load\n    inner()\nouter()\n",
        "load = print\ndef outer():\n    def inner():\n        load('plugin')\n    if (load := __import__):\n        inner()\nouter()\n",
        "load = print\ndef outer():\n    def inner():\n        load('plugin')\n    modules = [(load := __import__) for _ in [1]]\n    inner()\nouter()\n",
        "load = print\ndef outer():\n    class C:\n        def inner(self):\n            load('plugin')\n    load = __import__\n    C().inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    def other():\n        load = print\n    inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    global load\n    inner()\nouter()\n",
        "def load(loader=load):\n    pass\nload = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    inner()\nouter()\n",
    ]);
    assert_unrelated(&[
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    load = print\n    inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        nonlocal load\n        load('plugin')\n    load = print\n    inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    def load():\n        pass\n    inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    for load in [print]:\n        inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    with open('x') as load:\n        inner()\nouter()\n",
        "load = __import__\ndef outer():\n    def inner():\n        load('plugin')\n    import os as load\n    inner()\nouter()\n",
        "load = __import__\ndef use():\n    load('plugin')\n    load = print\nuse()\n",
    ]);
}

#[test]
fn python_aliases_escaping_a_returned_function_settle_against_its_final_bindings() {
    assert_rebound_gap(&[
        (
            "def outer():\n    load = __import__\n    def init():\n        global alias\n        alias = load\n    init()\nouter()\nalias('plugin')\n",
            "alias",
        ),
        (
            "def outer():\n    load = print\n    def init():\n        global alias\n        alias = load\n    load = __import__\n    init()\nouter()\nalias('plugin')\n",
            "alias",
        ),
        (
            "def outer():\n    alias = print\n    def mid():\n        load = print\n        def inner():\n            nonlocal alias\n            alias = load\n        load = __import__\n        inner()\n    mid()\n    alias('plugin')\nouter()\n",
            "alias",
        ),
    ]);
    assert_unrelated(&[
        "def outer():\n    load = print\n    def init():\n        global alias\n        alias = load\n    init()\nouter()\nalias('plugin')\n",
    ]);
}

#[test]
fn python_class_body_deletions_restore_global_lookups() {
    assert_loads_plugin(&[
        "load = __import__\nclass C:\n    load = print\n    del load\n    module = load('plugin')\n",
    ]);
    assert_rebound_gap(&[(
        "load = __import__\nclass C:\n    load = print\n    if cond:\n        del load\n    module = load('plugin')\n",
        "load",
    )]);
    assert_unrelated(&[
        "load = __import__\ndef f():\n    load = print\n    del load\n    load('plugin')\nf()\n",
    ]);
}

#[test]
fn python_nested_class_bodies_skip_enclosing_class_bindings() {
    assert_loads_plugin(&[
        "load = __import__\nclass Outer:\n    load = print\n    class Inner:\n        module = load('plugin')\n",
        "load = __import__\nclass Outer:\n    load = print\n    class Inner:\n        load = len\n        del load\n        module = load('plugin')\n",
        "def outer():\n    load = __import__\n    class Outer:\n        load = print\n        class Inner:\n            module = load('plugin')\nouter()\n",
        "load = print\nclass Outer:\n    load = __import__\n    class Inner(load('plugin')):\n        pass\n",
    ]);
    assert_unrelated(&[
        "load = print\nclass Outer:\n    load = __import__\n    class Inner:\n        module = load('plugin')\n",
        "load = __import__\nclass Outer:\n    pass\n    class Inner:\n        load = print\n        module = load('plugin')\n",
    ]);
}

#[test]
fn python_class_local_names_read_before_assignment_skip_enclosing_functions() {
    assert_loads_plugin(&[
        "load = __import__\ndef outer():\n    load = print\n    class C:\n        x = load('plugin')\n        load = print\nouter()\n",
        "load = __import__\ndef outer():\n    load = print\n    class C:\n        load = len\n        del load\n        x = load('plugin')\nouter()\n",
    ]);
    assert_rebound_gap(&[
        (
            "load = print\ndef outer():\n    load = len\n    class C:\n        x = load('plugin')\n        load = print\nload = __import__\nouter()\n",
            "load",
        ),
        (
            "load = __import__\ndef outer():\n    load = print\n    class C:\n        load = len\n        if cond:\n            del load\n        x = load('plugin')\nouter()\n",
            "load",
        ),
        (
            "load = print\ndef outer():\n    load = len\n    class C:\n        load = len\n        del load\n        x = load('plugin')\nload = __import__\nouter()\n",
            "load",
        ),
    ]);
    assert_unrelated(&[
        "load = __import__\ndef outer():\n    load = print\n    class C:\n        x = load('plugin')\nouter()\n",
        "load = __import__\ndef outer():\n    load = print\n    class C:\n        nonlocal load\n        x = load('plugin')\n        load = len\nouter()\n",
        "load = __import__\ndef outer():\n    load = print\n    class C:\n        load = len\n        x = load('plugin')\nouter()\n",
    ]);
}
