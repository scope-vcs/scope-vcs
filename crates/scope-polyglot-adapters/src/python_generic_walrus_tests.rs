use crate::python_loader_binding_tests::{
    assert_loads_plugin, assert_rebound_gap, assert_unrelated,
};

#[test]
fn python_generic_function_parameters_keep_their_loader_defaults() {
    assert_rebound_gap(&[
        (
            "def run[T](loader=__import__):\n    loader('plugin')\nrun()\n",
            "loader",
        ),
        (
            "async def run[T](loader=__import__):\n    loader('plugin')\n",
            "loader",
        ),
        (
            "def run[T: (int, str), U = list[int]](loader=__import__):\n    loader('plugin')\nrun()\n",
            "loader",
        ),
    ]);
}

#[test]
fn python_generic_function_parameters_shadow_module_loaders() {
    assert_unrelated(&[
        "load = __import__\ndef run[T: (int, str)](load):\n    load('plugin')\n",
        "load = __import__\ndef run[T = int](load):\n    load('plugin')\nrun(print)\n",
        "load = __import__\nasync def run[*Ts, **P](load):\n    load('plugin')\n",
    ]);
}

#[test]
fn python_generic_class_bases_still_resolve_loaders() {
    assert_loads_plugin(&[
        "load = __import__\nclass Box[T](load('plugin')):\n    pass\n",
        "load = __import__\nclass Box[T: (int, str)](load('plugin')):\n    pass\n",
    ]);
}

#[test]
fn python_assignment_expressions_bind_in_execution_order() {
    assert_loads_plugin(&[
        "((load := __import__), (alias := load), alias('plugin'))\n",
        "(alias := (load := __import__))\nalias('plugin')\n",
        "((alias := (load := __import__)), load('plugin'))\n",
        "((load := __import__), load('plugin'))\n",
        "def run():\n    ((load := __import__), (alias := load), alias('plugin'))\nrun()\n",
    ]);
    assert_rebound_gap(&[
        (
            "load = print\ndef run():\n    ((a := load), (b := a), b('plugin'))\nload = __import__\nrun()\n",
            "b",
        ),
        (
            "(lambda: ((load := __import__), (alias := load), alias('plugin')))()\n",
            "alias",
        ),
        (
            "load = __import__\n((load := print), load('plugin'))\n",
            "load",
        ),
        (
            "load = __import__\nmodules = [(alias := f) for f in [load]]\nalias('plugin')\n",
            "alias",
        ),
    ]);
    assert_unrelated(&[
        "((load := print), (alias := load), alias('plugin'))\n",
        "f = __import__\nmodules = [(alias := f) for f in [print]]\nalias('plugin')\n",
    ]);
}
