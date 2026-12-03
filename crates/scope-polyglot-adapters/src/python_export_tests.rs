use crate::{tests::*, *};
use std::collections::BTreeSet;

const ENTRY: &str = "main.py";
const INIT: &str = "pkg/__init__.py";
const HELPER: &str = "pkg/helper.py";

fn analyze(initializer: &str, entry: &str) -> AdapterResult {
    let (files, tracked) = snapshot(&[
        (INIT, initializer),
        (HELPER, "import secret\n"),
        ("secret.py", ""),
        ("pkg/other.py", "def helper():\n    return 1\n"),
        (ENTRY, entry),
    ]);
    analyze_python(&files, &tracked, MAX_ADAPTER_EDGES)
}

fn imports_from(result: &AdapterResult, source: &str) -> BTreeSet<AdapterEdge> {
    result
        .edges
        .iter()
        .filter(|edge| edge.source_key == source)
        .cloned()
        .collect()
}

#[test]
fn python_from_imports_of_attributes_the_package_defines_skip_the_same_named_submodule() {
    let initializers = [
        "def helper():\n    return 1\n",
        "async def helper():\n    return 1\n",
        "class helper:\n    pass\n",
        "helper = 1\n",
        "helper: int = 1\n",
        "helper: str | None = None\n",
        "helper: Callable[[int], str] = print\n",
        "first, helper = 1, 2\n",
        "other = helper = 1\n",
        "other = first, helper = 1, 2\n",
        "import json as helper\n",
        "from json import loads as helper\n",
        "from .other import helper\n",
        "if True:\n    pass\nhelper = 1\n",
        "if cond:\n    del helper\nhelper = 1\n",
        "try:\n    helper = 0\nexcept ImportError:\n    pass\nhelper = 1\n",
        "helper = 1\nif cond:\n    helper = 2\n",
        "match = 1\nhelper = 2\n",
        "if cond:\n    helper = 0\nhelper = 1\n",
    ];
    for initializer in initializers {
        let result = analyze(initializer, "from pkg import helper\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT))]),
            "{initializer}"
        );
        assert!(result.gaps.is_empty(), "{initializer}: {:?}", result.gaps);
    }
}

#[test]
fn python_from_imports_load_the_submodule_when_the_package_does_not_define_the_name() {
    let initializers = [
        "",
        "def other():\n    helper = 1\n",
        "def other(): helper = 1\n",
        "def initialize():\n    helper = 42\ninitialize()\n",
        "def initialize():\n    global other\n    helper = 42\ninitialize()\n",
        "class Other:\n    helper = 1\n",
        "if True:\n    def other():\n        helper = 1\n",
        "class Other:\n    if True:\n        helper = 1\n\n    def method(self):\n        del helper\n",
        "helper = 1; del helper\n",
        "helper = 1\ndel helper\n",
        "first, helper = 1, 2\ndel (first, helper)\n",
        "helper = [1]\ndel helper[0], helper\n",
        "helper: int\n",
        "helper: str | None\n",
        "helper: Annotated[int, Field(default=1)]\n",
        "helper: int == 1\n",
        "from . import helper\n",
        "from .helper import helper\n",
        "from pkg import helper\n",
        "import pkg.helper as helper\n",
        "def other(): (helper := 1)\n",
        "def other():\n    if (helper := 1):\n        pass\n",
        "callback = lambda: (helper := 1)\n",
    ];
    for initializer in initializers {
        let result = analyze(initializer, "from pkg import helper\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT)), import(ENTRY, file(HELPER))]),
            "{initializer}"
        );
        assert!(result.gaps.is_empty(), "{initializer}: {:?}", result.gaps);
    }
}

#[test]
fn python_sources_with_a_byte_order_mark_keep_their_first_import() {
    let entry = "__main__.py";
    let (files, tracked) = snapshot(&[(entry, "\u{feff}import helper\n"), ("helper.py", "")]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, entry),
        BTreeSet::from([import(entry, file("helper.py"))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_from_imports_through_dynamic_or_conditional_package_exports_are_uncertain() {
    for initializer in [
        "from .other import *\n",
        "def __getattr__(name):\n    return name\n",
        "__getattr__ = lambda name: 42\n",
        "__getattr__ = make_hook()\n",
        "__getattr__: object = make_hook()\n",
        "from .other import __getattr__\n",
        "import secret as __getattr__\n",
        "class __getattr__:\n    pass\n",
        "if cond:\n    __getattr__ = make_hook()\n",
        "def setup():\n    global __getattr__\n    __getattr__ = lambda name: 42\n",
        "(__getattr__ := make_hook())\n",
        "if True:\n    helper = 1\n",
        "if True: helper = 1\n",
        "if True:\n    pass\nelse:\n    def helper():\n        return 1\n",
        "try:\n    from .other import helper\nexcept ImportError:\n    pass\n",
        "helper = 1\nif cond:\n    del helper\n",
        "helper = 1\nif cond: del helper\n",
        "for helper in range(1):\n    pass\n",
        "with open(path) as helper:\n    pass\n",
        "with ctx() as (helper,):\n    pass\n",
        "with (ctx() as a, ctx() as [b, helper]):\n    pass\n",
        "helper = 1\ntry:\n    raise ValueError\nexcept ValueError as helper:\n    pass\n",
        "helper = 1\ntry:\n    pass\nexcept* ValueError as helper:\n    pass\n",
        "helper = 1\nif cond:\n    try:\n        pass\n    except (KeyError, ValueError) as helper:\n        pass\n",
        "if cond:\n    from .other import *\n",
        "match value:\n    case 1:\n        helper = 1\n",
        "match 1:\n    case helper:\n        pass\n",
        "match 1:\n    case [*helper]:\n        pass\n",
        "if (helper := 1): pass\n",
        "while (helper := 1):\n    break\n",
        "(helper := 1)\n",
        "other = [value for value in range(1) if (helper := value)]\n",
        "if cond:\n    print(helper := 1)\n",
        "def initialize():\n    global helper\n    helper = 42\ninitialize()\n",
        "def initialize(): global helper; helper = 42\ninitialize()\n",
        "class Setup:\n    def run(self):\n        global other, helper\n        from json import loads as helper\nSetup().run()\n",
        "helper = 42\ndef cleanup():\n    global helper\n    del helper\ncleanup()\n",
        "def cleanup():\n    global helper\n    del helper\nhelper = 42\ncleanup()\n",
        "def cleanup(): global helper; del helper\nhelper = 42\ncleanup()\n",
    ] {
        let result = analyze(initializer, "from pkg import helper\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT))]),
            "{initializer}"
        );
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                ENTRY,
                "Python import from pkg import helper binds either an attribute of pkg/__init__.py or submodule pkg/helper.py, and that initializer is not statically analyzable",
            )]),
            "{initializer}"
        );
    }
}

#[test]
fn python_from_imports_through_unmaterialized_package_initializers_are_uncertain() {
    let (mut files, tracked) = snapshot(&[(HELPER, ""), (ENTRY, "from pkg import helper\n")]);
    files.push(unmaterialized(INIT));
    let tracked = tracked
        .into_iter()
        .chain([INIT.to_owned()])
        .collect::<BTreeSet<_>>();

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT))])
    );
    assert!(
        result
            .gaps
            .iter()
            .any(|gap| gap.path == ENTRY && gap.reason.contains("submodule pkg/helper.py")),
        "{:?}",
        result.gaps
    );
}

#[test]
fn python_relative_from_imports_respect_attributes_the_package_defines() {
    let source = "pkg/user.py";
    let (files, tracked) = snapshot(&[
        (INIT, "def helper():\n    return 1\n"),
        (HELPER, ""),
        (source, "from . import helper\n"),
        (ENTRY, "from .pkg import helper\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, source),
        BTreeSet::from([import(source, file(INIT))])
    );
    assert!(result.gaps.iter().all(|gap| gap.path != source));
}

#[test]
fn python_dotted_imports_always_load_the_submodule() {
    let result = analyze("def helper():\n    return 1\n", "import pkg.helper\n");

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT)), import(ENTRY, file(HELPER))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_indented_imports_still_resolve() {
    let result = analyze(
        "",
        "try:\n    import secret\nexcept ImportError:\n\tfrom pkg import helper\n",
    );

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([
            import(ENTRY, file("secret.py")),
            import(ENTRY, file(INIT)),
            import(ENTRY, file(HELPER)),
        ])
    );
}

#[test]
fn python_wildcard_imports_load_submodules_the_package_lists_in_all() {
    for initializer in [
        "__all__ = ['helper']\n",
        "__all__ = ('helper',)\n",
        "__all__: list[str] = [\"helper\"]\n",
        "__all__ = []\n__all__ += ['helper']\n",
        "__all__ = []\n__all__.append('helper')\n",
        "__all__ = []\n__all__.extend(['helper'])\n",
        "if cond:\n    __all__ = get_exports()\n__all__ = ['helper']\n",
        "__all__ = ['hel\\x70er']\n",
        "__all__ = ['hel\\160er']\n",
        "__all__ = ['hel\\u0070er']\n",
        "__all__ = [\"hel\\U00000070er\"]\n",
        "__all__ = ['hel' \"per\"]\n",
        "__all__ = [r'helper']\n",
        "__all__ = [U'helper']\n",
        "__all__ = ['''helper''']\n",
    ] {
        let result = analyze(initializer, "from pkg import *\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT)), import(ENTRY, file(HELPER))]),
            "{initializer}"
        );
        assert!(result.gaps.is_empty(), "{initializer}: {:?}", result.gaps);
    }
}

#[test]
fn python_wildcard_imports_skip_listed_names_the_package_defines_or_omits() {
    for initializer in [
        "__all__ = ['helper']\ndef helper():\n    pass\n",
        "",
        "helper = 1\n",
        "__all__ = ['helper']\ndel __all__\n",
        "__all__ = ['other_name']\nother_name = 1\n",
        "__all__ = [r'hel\\x70er']\n",
    ] {
        let result = analyze(initializer, "from pkg import *\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT))]),
            "{initializer}"
        );
        assert!(result.gaps.is_empty(), "{initializer}: {:?}", result.gaps);
    }
}

#[test]
fn python_wildcard_imports_through_dynamic_all_are_uncertain() {
    for initializer in [
        "__all__ = get_exports()\n",
        "if cond:\n    __all__ = ['helper']\n",
        "__all__ = ['other'] + extra\n",
        "__all__ = ['other']\n__all__.append(name)\n",
        "__all__ = ['other']\nif cond:\n    del __all__\n",
        "def configure():\n    __all__.append('helper')\n",
        "__all__ = []\ndef init_all():\n    __all__.append('helper')\ninit_all()\n",
        "def init_all():\n    global __all__\n    __all__ = ['helper']\ninit_all()\n",
        "__all__ = ['other']\ndef cleanup():\n    global __all__\n    del __all__\ncleanup()\n",
        "def cleanup():\n    global __all__\n    del __all__\n__all__ = ['other']\ncleanup()\n",
        "__all__ = ['other']\ndef init_all():\n    __all__[:] = ['helper']\n",
        "__all__ = ['hel\\N{LATIN SMALL LETTER P}er']\n",
        "__all__ = ['hel\\qer']\n",
        "__all__ = ['hel\\xper']\n",
        "__all__ = [b'helper']\n",
        "__all__ = [f'helper']\n",
        "__all__ = ['other']\n__all__.append('hel\\N{LATIN SMALL LETTER P}er')\n",
    ] {
        let result = analyze(initializer, "from pkg import *\n");

        assert_eq!(
            imports_from(&result, ENTRY),
            BTreeSet::from([import(ENTRY, file(INIT))]),
            "{initializer}"
        );
        assert_eq!(
            result.gaps,
            BTreeSet::from([gap(
                ENTRY,
                "Python import from pkg import * loads the submodules pkg/__init__.py lists in __all__, and that list is not statically analyzable",
            )]),
            "{initializer}"
        );
    }
}

#[test]
fn python_wildcard_imports_through_unmaterialized_package_initializers_are_uncertain() {
    let (mut files, tracked) = snapshot(&[(HELPER, ""), (ENTRY, "from pkg import *\n")]);
    files.push(unmaterialized(INIT));
    let tracked = tracked
        .into_iter()
        .chain([INIT.to_owned()])
        .collect::<BTreeSet<_>>();

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT))])
    );
    assert!(
        result
            .gaps
            .iter()
            .any(|gap| gap.path == ENTRY && gap.reason.contains("__all__")),
        "{:?}",
        result.gaps
    );
}

#[test]
fn python_wildcard_imports_of_packages_without_submodules_need_no_all() {
    let (files, tracked) = snapshot(&[
        (INIT, "__all__ = get_exports()\n"),
        (ENTRY, "from pkg import *\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_namespace_package_entry_points_run_every_enclosing_initializer_within_the_root() {
    let cases = [
        (
            "pkg/ns/__main__.py",
            "pkg/__init__.py",
            "pkg/boot.py",
            vec![],
        ),
        (
            "src/pkg/ns/__main__.py",
            "src/pkg/__init__.py",
            "src/pkg/boot.py",
            vec![("pyproject.toml", ""), ("src/__init__.py", "")],
        ),
    ];
    for (entry, initializer, boot, mut sources) in cases {
        sources.extend([(entry, ""), (initializer, "import pkg.boot\n"), (boot, "")]);
        let (files, tracked) = snapshot(&sources);

        let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

        assert_eq!(
            imports_from(&result, entry),
            BTreeSet::from([import(entry, file(initializer))]),
            "{entry}"
        );
        assert!(
            imports_from(&result, initializer).contains(&import(initializer, file(boot))),
            "{entry}: {:?}",
            result.edges
        );
        assert!(result.gaps.is_empty(), "{entry}: {:?}", result.gaps);
    }
}

#[test]
fn python_test_files_run_their_contiguous_enclosing_package_initializers() {
    let (files, tracked) = snapshot(&[
        ("pkg/test_example.py", ""),
        ("pkg/conftest.py", ""),
        ("pkg/views_test.py", ""),
        ("pkg/helpers.py", ""),
        ("pkg/__init__.py", "import boot\n"),
        ("boot.py", ""),
        ("outer/__init__.py", ""),
        ("outer/mid/suite/__init__.py", ""),
        ("outer/mid/suite/test_deep.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    for test in [
        "pkg/test_example.py",
        "pkg/conftest.py",
        "pkg/views_test.py",
    ] {
        assert_eq!(
            imports_from(&result, test),
            BTreeSet::from([import(test, file("pkg/__init__.py"))]),
            "{test}"
        );
    }
    assert!(imports_from(&result, "pkg/helpers.py").is_empty());
    assert_eq!(
        imports_from(&result, "pkg/__init__.py"),
        BTreeSet::from([import("pkg/__init__.py", file("boot.py"))])
    );
    assert_eq!(
        imports_from(&result, "outer/mid/suite/test_deep.py"),
        BTreeSet::from([import(
            "outer/mid/suite/test_deep.py",
            file("outer/mid/suite/__init__.py")
        )])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_initializer_re_exports_from_a_same_named_foreign_package_define_the_attribute() {
    let (files, tracked) = snapshot(&[
        (INIT, "from other.pkg import helper\n"),
        (HELPER, "import secret\n"),
        ("secret.py", ""),
        ("other/__init__.py", ""),
        ("other/pkg/__init__.py", "helper = 42\n"),
        (ENTRY, "from pkg import helper\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}

#[test]
fn python_from_imports_resolve_submodules_after_a_package_attribute_hook_is_deleted() {
    let result = analyze(
        "__getattr__ = lambda name: 42\ndel __getattr__\n",
        "from pkg import helper\n",
    );

    assert_eq!(
        imports_from(&result, ENTRY),
        BTreeSet::from([import(ENTRY, file(INIT)), import(ENTRY, file(HELPER))])
    );
    assert!(result.gaps.is_empty(), "{:?}", result.gaps);
}
