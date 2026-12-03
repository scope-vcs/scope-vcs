use crate::{
    python_dynamic_import_tests::{analyze, loaded_files},
    python_lexer::tokenize,
    python_loader_binding_tests::{assert_loads_plugin, assert_rebound_gap, assert_unrelated},
    python_loaders::dynamic_imports,
};

#[test]
fn python_global_declarations_read_module_loaders_past_enclosing_locals() {
    assert_loads_plugin(&[
        "load = __import__\ndef outer():\n    load = print\n    def inner():\n        global load\n        load('plugin')\n",
        "load = __import__\ndef outer():\n    load = print\n    def inner():\n        global load\n        f = lambda: load('plugin')\n",
        "load = __import__\ndef outer():\n    load = print\n    def inner():\n        global load\n        def deeper():\n            load('plugin')\n",
        "load = __import__\ndef outer():\n    load = print\n    def inner():\n        def deeper():\n            load('plugin')\n        global load\n",
        "import importlib\ndef outer():\n    importlib = object()\n    def inner():\n        global importlib\n        importlib.import_module('plugin')\n",
        "load = print\ndef outer():\n    load = __import__\n    def inner():\n        nonlocal load\n        load('plugin')\n",
    ]);
}

#[test]
fn python_global_declarations_observe_later_module_rebinding() {
    assert_rebound_gap(&[
        (
            "load = __import__\ndef outer():\n    load = print\n    def inner():\n        global load\n        load('plugin')\nload = print\n",
            "load",
        ),
        (
            "load = __import__\ndef outer():\n    load = print\n    def inner():\n        global load\n        def deeper():\n            load('plugin')\nload = print\n",
            "load",
        ),
        (
            "import importlib\ndef outer():\n    importlib = object()\n    def inner():\n        global importlib\n        importlib.import_module('plugin')\nimportlib = object()\n",
            "importlib.import_module",
        ),
    ]);
}

#[test]
fn python_enclosing_locals_still_shadow_undeclared_module_loaders() {
    let result = analyze(
        "load = __import__\ndef outer():\n    load = print\n    def inner():\n        load('plugin')\n",
    );

    assert!(loaded_files(&result).is_empty());
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_loop_carried_loader_bindings_are_gaps() {
    assert_rebound_gap(&[
        (
            "load = print\nfor _ in range(2):\n    load('plugin')\n    load = __import__\n",
            "load",
        ),
        (
            "load = print\nfor _ in range(2): load('plugin'); load = __import__\n",
            "load",
        ),
        (
            "load = print\nwhile cond:\n    load('plugin')\n    load = __import__\n",
            "load",
        ),
        (
            "load = print\nwhile load('plugin'):\n    load = __import__\n",
            "load",
        ),
        (
            "async def main():\n    load = print\n    async for _ in source():\n        load('plugin')\n        load = __import__\n",
            "load",
        ),
        (
            "a = print\nb = print\nfor _ in range(3):\n    a('plugin')\n    a = b\n    b = __import__\n",
            "a",
        ),
        (
            "load = print\nfor _ in outer:\n    for _ in inner:\n        load('plugin')\n    load = __import__\n",
            "load",
        ),
        (
            "a = print\nb = print\nfor _ in range(2):\n    a('plugin')\n    for _ in range(2):\n        a = b\n        b = __import__\n    b = print\n",
            "a",
        ),
        (
            "import importlib\nreal = importlib.import_module\nimportlib.import_module = print\nfor _ in range(2):\n    importlib.import_module('plugin')\n    importlib.import_module = real\n",
            "importlib.import_module",
        ),
    ]);
}

#[test]
fn python_loop_bodies_that_bind_before_calling_keep_exact_loaders() {
    assert_loads_plugin(&[
        "import importlib\nfor _ in range(2):\n    load = importlib.import_module\n    load('plugin')\n",
        "import importlib\nload = print\nfor _ in range(2):\n    load = importlib.import_module\n    load('plugin')\n",
        "import importlib\nload = importlib.import_module\nfor _ in load('plugin'):\n    load = print\n",
        "import importlib\nload = importlib.import_module\nwhile cond:\n    load('plugin')\n",
    ]);
}

#[test]
fn python_loop_calls_are_reported_once() {
    for (source, expected) in [
        (
            "import importlib\nfor _ in a:\n    for _ in b:\n        load = importlib.import_module\n        load('plugin')\n",
            Ok(()),
        ),
        (
            "load = print\nfor _ in a:\n    while b:\n        load('plugin')\n        load = __import__\n",
            Err(()),
        ),
    ] {
        let requests = dynamic_imports(&tokenize(source));

        assert_eq!(
            requests
                .iter()
                .map(|request| request.as_ref().map(|_| ()).map_err(|_| ()))
                .collect::<Vec<_>>(),
            vec![expected],
            "{source}"
        );
    }
}

fn nested_loops(depth: usize, body: &str) -> String {
    let mut source = String::from("load = print\n");
    for level in 0..depth {
        source.push_str(&format!("{}for i in range(1):\n", "    ".repeat(level)));
    }
    let indent = "    ".repeat(depth);
    for line in body.lines() {
        source.push_str(&format!("{indent}{line}\n"));
    }
    source
}

#[test]
fn python_deeply_nested_loops_analyze_in_bounded_work() {
    let filler = "x = 1\n".repeat(600);
    assert_loads_plugin(&[&nested_loops(20, "__import__('plugin')")]);
    assert_rebound_gap(&[
        (
            &nested_loops(20, "load('plugin')\nload = __import__"),
            "load",
        ),
        (
            &nested_loops(20, &format!("{filler}load('plugin')\nload = __import__")),
            "load",
        ),
    ]);
}

#[test]
fn python_class_names_bind_after_their_bodies_run() {
    assert_loads_plugin(&[
        "load = __import__\nclass load:\n    plugin = load('plugin')\n",
        "load = __import__\nclass load(load('plugin')):\n    pass\n",
    ]);
    assert_unrelated(&["load = __import__\nclass load:\n    pass\nload('plugin')\n"]);
    assert_rebound_gap(&[(
        "load = __import__\nclass load:\n    def f(self):\n        load('plugin')\n",
        "load",
    )]);
}
