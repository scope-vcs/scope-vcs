use super::*;
use std::collections::BTreeSet;

pub(crate) fn snapshot(files: &[(&str, &str)]) -> (Vec<AdapterInputFile>, BTreeSet<String>) {
    let inputs = files
        .iter()
        .map(|(path, content)| AdapterInputFile {
            path: (*path).into(),
            content: Some((*content).into()),
        })
        .collect::<Vec<_>>();
    let tracked = files.iter().map(|(path, _)| (*path).to_owned()).collect();
    (inputs, tracked)
}

pub(crate) fn unmaterialized(path: &str) -> AdapterInputFile {
    AdapterInputFile {
        path: path.into(),
        content: None,
    }
}

pub(crate) fn edge(
    source: (AdapterNodeKind, &str),
    target: (AdapterNodeKind, &str),
    kind: AdapterEdgeKind,
) -> AdapterEdge {
    AdapterEdge {
        source_kind: source.0,
        source_key: source.1.into(),
        target_kind: target.0,
        target_key: target.1.into(),
        kind,
        precision: match kind {
            AdapterEdgeKind::ConfigReference => AdapterEdgePrecision::Heuristic,
            AdapterEdgeKind::Import
            | AdapterEdgeKind::PackageMember
            | AdapterEdgeKind::ManifestDependency
            | AdapterEdgeKind::Include => AdapterEdgePrecision::Confirmed,
        },
    }
}

pub(crate) fn reference(source: &str, target: &str) -> AdapterEdge {
    edge(
        (AdapterNodeKind::File, source),
        (AdapterNodeKind::File, target),
        AdapterEdgeKind::ConfigReference,
    )
}

pub(crate) fn import(source: &str, target: (AdapterNodeKind, &str)) -> AdapterEdge {
    edge(
        (AdapterNodeKind::File, source),
        target,
        AdapterEdgeKind::Import,
    )
}

pub(crate) fn gap(path: &str, reason: &str) -> AdapterGap {
    AdapterGap {
        path: path.into(),
        reason: reason.into(),
    }
}

pub(crate) fn file(path: &str) -> (AdapterNodeKind, &str) {
    (AdapterNodeKind::File, path)
}

pub(crate) fn package(key: &str) -> (AdapterNodeKind, &str) {
    (AdapterNodeKind::Package, key)
}

pub(crate) fn external(key: &str) -> (AdapterNodeKind, &str) {
    (AdapterNodeKind::External, key)
}

#[test]
fn path_references_keep_tracked_targets_alive_without_confirming_them() {
    let (mut files, tracked) = snapshot(&[
        (
            "deploy/Dockerfile",
            "FROM python:3.12\nCOPY requirements.txt /app/\nCOPY scripts/build.sh /app/build.sh\nRUN ./scripts/build.sh && cat /etc/passwd\n",
        ),
        (
            ".github/workflows/deploy.yml",
            "jobs:\n  deploy:\n    steps:\n      - run: ./scripts/deploy.sh --env=prod\n      - uses: actions/checkout@v4\n      - run: curl https://example.com/scripts/build.sh\n",
        ),
        (
            "web/styles/main.css",
            "@font-face { src: url('../fonts/inter.woff2') format('woff2'); }\n.hero { background: url(../images/hero.png?v=2); }\n",
        ),
        (
            "web/index.html",
            "<script src=\"./app.js\"></script>\n<link href=\"styles/main.css\" rel=\"stylesheet\">\n",
        ),
        (
            "Makefile",
            "deploy:\n\tbash scripts/deploy.sh $(ENV)\nbuild: scripts/build.sh\n\t../outside.sh\n",
        ),
        (
            "config/app.json",
            "{\"schema\": \"./schema.json\", \"script\": \"scripts/deploy.sh\", \"self\": \"app.json\"}",
        ),
        ("config/schema.json", "{}"),
        ("pnpm-lock.yaml", "scripts/build.sh: ./scripts/deploy.sh\n"),
        ("requirements.txt", "requests\n"),
        ("scripts/build.sh", "echo build\n"),
        ("scripts/deploy.sh", "echo deploy\n"),
        ("web/app.js", "start()\n"),
        ("web/fonts/inter.woff2", ""),
        ("web/images/hero.png", ""),
    ]);
    files.push(unmaterialized("infra/compose.yaml"));

    let result = analyze_path_references(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            reference(".github/workflows/deploy.yml", "scripts/deploy.sh"),
            reference("Makefile", "scripts/build.sh"),
            reference("Makefile", "scripts/deploy.sh"),
            reference("config/app.json", "config/schema.json"),
            reference("config/app.json", "scripts/deploy.sh"),
            reference("deploy/Dockerfile", "requirements.txt"),
            reference("deploy/Dockerfile", "scripts/build.sh"),
            reference("web/index.html", "web/app.js"),
            reference("web/index.html", "web/styles/main.css"),
            reference("web/styles/main.css", "web/fonts/inter.woff2"),
            reference("web/styles/main.css", "web/images/hero.png"),
        ])
    );
    assert!(!result.analyzed_files.contains("pnpm-lock.yaml"));
    assert!(!result.analyzed_files.contains("requirements.txt"));
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            "infra/compose.yaml",
            "source content is not materialized"
        )])
    );
}

#[test]
fn path_reference_scanning_is_bounded_per_file() {
    let targets = (0..600)
        .map(|index| format!("assets/{index:03}.svg"))
        .collect::<Vec<_>>();
    let listing = targets
        .iter()
        .map(|target| format!("\"{target}\""))
        .collect::<Vec<_>>()
        .join(",");
    let oversized = format!("\"{}\"", "assets/000.svg ".repeat(40_000));
    let mut entries = vec![
        ("manifest.json", listing.as_str()),
        ("huge.json", oversized.as_str()),
    ];
    entries.extend(targets.iter().map(|target| (target.as_str(), "")));
    let (files, tracked) = snapshot(&entries);

    let result = analyze_path_references(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(result.edges.len(), 512);
    assert!(
        result
            .edges
            .iter()
            .all(|edge| edge.source_key == "manifest.json")
    );
    assert!(!result.analyzed_files.contains("huge.json"));
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap("huge.json", "source exceeds the 524288 byte analysis limit"),
            gap(
                "manifest.json",
                "path references exceed the 512 per-file limit"
            ),
        ])
    );
}

#[test]
fn python_imports_resolve_through_pyproject_source_roots() {
    let engine = "src/app/core/engine.py";
    let (files, tracked) = snapshot(&[
        (
            "pyproject.toml",
            "[project]\nname = \"app\"\n\n[tool.setuptools.packages.find]\nwhere = [\"src\"]  # layout\n",
        ),
        (
            engine,
            concat!(
                "\"\"\"\nimport fake_in_docstring\n\"\"\"\n",
                "from __future__ import annotations\n",
                "from ..utils import helper\n",
                "from . import models, missing_name\n",
                "from app.core import (\n    service as svc,\n    settings,\n)\n",
                "import app.cli, requests.adapters as adapters\n",
                "import numpy.linalg \\\n    , yaml\n",
                "import app.plugins\n",
                "from .missing import thing\n",
                "from ..... import beyond\n",
                "text = 'from fake import nothing'\n",
                "if TYPE_CHECKING: from app.core.types import Alias\n",
                "import importlib\n",
                "plugin = importlib.import_module(name)\n",
                "loader = importlib.import_module(\"app.plugins.loader\")\n",
                "legacy = __import__(f\"app.{name}\")\n",
            ),
        ),
        ("src/app/__init__.py", ""),
        ("src/app/cli/__init__.py", ""),
        ("src/app/core/__init__.py", ""),
        ("src/app/core/models.py", ""),
        ("src/app/core/service.py", ""),
        ("src/app/core/settings.pyi", ""),
        ("src/app/core/types.py", ""),
        ("src/app/plugins/loader.py", ""),
        ("src/app/utils/helper.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    let edges = result
        .edges
        .iter()
        .filter(|edge| edge.source_key == engine)
        .cloned()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        edges,
        BTreeSet::from([
            import(engine, external("__future__")),
            import(engine, external("importlib")),
            import(engine, external("numpy")),
            import(engine, external("requests")),
            import(engine, external("yaml")),
            import(engine, file("src/app/__init__.py")),
            import(engine, file("src/app/cli/__init__.py")),
            import(engine, file("src/app/core/__init__.py")),
            import(engine, file("src/app/core/models.py")),
            import(engine, file("src/app/core/service.py")),
            import(engine, file("src/app/core/settings.pyi")),
            import(engine, file("src/app/core/types.py")),
            import(engine, file("src/app/plugins/loader.py")),
            import(engine, file("src/app/utils/helper.py")),
            import(engine, package("py:src/app/plugins")),
        ])
    );
    assert!(
        result
            .edges
            .iter()
            .all(|edge| edge.precision == AdapterEdgePrecision::Confirmed)
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap(
                engine,
                "dynamic import with a non-literal module: __import__"
            ),
            gap(
                engine,
                "dynamic import with a non-literal module: import_module"
            ),
            gap(
                engine,
                "unresolved relative import: from ..... import beyond"
            ),
            gap(
                engine,
                "unresolved relative import: from .missing import thing"
            ),
        ])
    );
}

#[test]
fn python_source_roots_come_from_setup_cfg_and_poetry() {
    let test = "tests/test_tools.py";
    let (files, tracked) = snapshot(&[
        (
            "services/api/setup.cfg",
            "[metadata]\nname = api\n\n[options]\npackage_dir =\n    = lib\n",
        ),
        (
            "tools/pyproject.toml",
            "[tool.poetry]\npackages = [\n  { include = \"tool\", from = \"source\" },\n]\n",
        ),
        ("services/api/lib/apimod.py", ""),
        ("tools/source/tool/__init__.py", ""),
        ("tools/source/tool/run.py", ""),
        (
            test,
            "import apimod\nfrom tool.run import main\nimport tool\n",
        ),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(test, file("services/api/lib/apimod.py")),
            import(test, file("tools/source/tool/__init__.py")),
            import(test, file("tools/source/tool/run.py")),
        ])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn python_imports_prefer_the_importing_project_and_run_parent_package_initializers() {
    let entry = "services/b/src/__main__.py";
    let script = "run.py";
    let (files, tracked) = snapshot(&[
        ("services/a/pyproject.toml", "[project]\nname = \"a\"\n"),
        ("services/a/src/common.py", ""),
        ("services/b/pyproject.toml", "[project]\nname = \"b\"\n"),
        ("services/b/src/common.py", ""),
        ("services/b/src/pkg/__init__.py", "from pkg import boot\n"),
        ("services/b/src/pkg/boot.py", ""),
        ("services/b/src/pkg/sub/__init__.py", ""),
        ("services/b/src/pkg/sub/child.py", ""),
        (entry, "import common\nimport pkg.sub.child\n"),
        (script, "import common\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(entry, file("services/b/src/common.py")),
            import(entry, file("services/b/src/pkg/__init__.py")),
            import(entry, file("services/b/src/pkg/sub/__init__.py")),
            import(entry, file("services/b/src/pkg/sub/child.py")),
            import(
                "services/b/src/pkg/__init__.py",
                file("services/b/src/pkg/boot.py")
            ),
        ])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            script,
            "ambiguous Python import: common matches services/a/src/common.py, services/b/src/common.py"
        )])
    );
}

#[test]
fn python_scripts_import_their_own_directory_and_package_siblings_are_uncertain() {
    let script = "scripts/main.py";
    let packaged = "pkg/main.py";
    let (files, tracked) = snapshot(&[
        (
            script,
            "import helper\nimport util.strings\nimport os\nimport shared\n",
        ),
        ("scripts/helper.py", ""),
        ("scripts/util/__init__.py", ""),
        ("scripts/util/strings.py", ""),
        ("scripts/shared.py", ""),
        ("shared.py", ""),
        (packaged, "import helper\nimport os\n"),
        ("pkg/__init__.py", ""),
        ("pkg/helper.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(script, external("os")),
            import(script, file("scripts/helper.py")),
            import(script, file("scripts/util/__init__.py")),
            import(script, file("scripts/util/strings.py")),
            import(packaged, external("os")),
        ])
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap(
                script,
                "Python import shared resolves to scripts/shared.py when scripts/main.py runs directly as a script and to shared.py otherwise"
            ),
            gap(
                packaged,
                "Python import helper resolves to pkg/helper.py only when pkg/main.py runs directly as a script"
            ),
        ])
    );
}

#[test]
fn python_source_roots_survive_large_multiline_toml_values_in_linear_time() {
    let mut pyproject = String::from(
        "[project]\nname = \"app\"\ndescription = \"\"\"\n[tool.setuptools.packages.find]\nwhere = [\"decoy\"]\n\"\"\"\n[tool.ruff]\nextend-exclude = [\n",
    );
    for index in 0..20_000 {
        pyproject.push_str(&format!("  \"generated/{index:05}]#\",  # ['{{\n"));
    }
    pyproject.push_str("]\n[tool.setuptools.packages.find]\nwhere = [\n  \"lib\",  # layout\n]\n");
    assert!(pyproject.len() > 512 * 1024);
    let entry = "run.py";
    let (files, tracked) = snapshot(&[
        ("pyproject.toml", &pyproject),
        ("lib/core.py", ""),
        ("decoy/shadow.py", ""),
        (entry, "import core\nimport shadow\n"),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(entry, external("shadow")),
            import(entry, file("lib/core.py")),
        ])
    );
}

#[test]
fn go_packages_connect_sibling_files_and_resolve_module_imports() {
    let main = "cmd/server/main.go";
    let store = "internal/store/store.go";
    let cache = "internal/store/cache.go";
    let (mut files, mut tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app // root\n\ngo 1.22\n\nrequire github.com/pkg/errors v0.9.1\n\nreplace (\n\texample.com/legacy => ./third_party/legacy\n\texample.com/shared => ./libs/shared\n\tgithub.com/x/y => github.com/z/y v1.0.0\n)\n",
        ),
        ("libs/shared/go.mod", "module example.com/shared\n"),
        (
            main,
            concat!(
                "package main\n\n",
                "import (\n",
                "\t\"fmt\"\n",
                "\tnethttp \"net/http\"\n",
                "\t_ \"embed\"\n",
                "\t. \"strings\"\n",
                "\t// \"example.com/app/commented\"\n",
                "\t/* \"example.com/app/blocked\" */\n",
                "\t\"example.com/app/internal/store\"\n",
                "\t\"example.com/shared/log\"\n",
                "\t\"example.com/legacy/codec\"\n",
                "\t\"example.com/app/internal/missing\"\n",
                "\t`github.com/pkg/errors`\n",
                "\t\"C\"\n",
                ")\n\n",
                "func main() { _ = \"example.com/app/late\" }\n",
                "import \"example.com/app/after\"\n",
            ),
        ),
        (store, "package store\n\nimport \"sync\"\n"),
        (cache, "package store\n"),
        ("cmd/server/main_test.go", "package main\n"),
        (
            "internal/store/store_test.go",
            "package store_test\n\nimport \"example.com/app/internal/store\"\n",
        ),
        ("tools/gen.go", "// generator\npackage main\n"),
        ("internal/store/testdata/fixture.go", "package fixture\n"),
        ("internal/missing/README.md", ""),
        ("libs/shared/log/log.go", "package log\n"),
        ("third_party/legacy/codec/codec.go", "package codec\n"),
    ]);
    files.push(unmaterialized("internal/store/lazy.go"));
    tracked.insert("internal/store/lazy.go".into());

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let member = |path, key| {
        [
            edge(file(path), package(key), AdapterEdgeKind::PackageMember),
            edge(package(key), file(path), AdapterEdgeKind::PackageMember),
        ]
    };
    let mut expected = BTreeSet::from([
        import(main, external("embed")),
        import(main, external("fmt")),
        import(main, external("github.com/pkg/errors")),
        import(main, external("net/http")),
        import(main, external("strings")),
        import(main, package("go:internal/store")),
        import(main, package("go:third_party/legacy/codec")),
        import(main, package("go:libs/shared/log")),
        import(store, external("sync")),
    ]);
    expected.extend(member(main, "go:cmd/server"));
    expected.insert(edge(
        file("cmd/server/main_test.go"),
        package("go:cmd/server"),
        AdapterEdgeKind::PackageMember,
    ));
    expected.insert(import(
        "internal/store/store_test.go",
        package("go:internal/store"),
    ));
    expected.extend(member("tools/gen.go", "go:tools"));
    expected.extend(member(store, "go:internal/store"));
    expected.extend(member(cache, "go:internal/store"));
    expected.extend(member("libs/shared/log/log.go", "go:libs/shared/log"));
    expected.extend(member(
        "third_party/legacy/codec/codec.go",
        "go:third_party/legacy/codec",
    ));
    assert_eq!(result.edges, expected);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.source))
            .collect::<Vec<_>>(),
        [
            (main, "go package main"),
            ("tools/gen.go", "go package main")
        ]
    );
    assert!(
        !result
            .analyzed_files
            .contains("internal/store/testdata/fixture.go")
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([
            gap(
                main,
                "unresolved Go package import: example.com/app/internal/missing"
            ),
            gap(
                main,
                "cgo import \"C\" may reference native C sources or headers not analyzed by the Go adapter"
            ),
            gap(
                "internal/store/lazy.go",
                "source content is not materialized"
            ),
        ])
    );
}

#[test]
fn go_ignores_dot_and_underscore_prefixed_source_files() {
    let main = "main.go";
    let lib = "lib/lib.go";
    let (files, tracked) = snapshot(&[
        ("go.mod", "module example.com/app\n"),
        (main, "package main\n\nimport \"example.com/app/lib\"\n"),
        (lib, "package lib\n"),
        (
            "lib/_scratch.go",
            "package lib\n\nimport \"example.com/app/secret\"\n",
        ),
        (
            "lib/.hidden.go",
            "package lib\n\nimport \"example.com/app/secret\"\n",
        ),
        ("lib/_scratch_test.go", "package lib\n"),
        ("secret/secret.go", "package secret\n"),
        ("_main.go", "package main\n"),
        (".main.go", "package main\n"),
        ("_tools/gen.go", "package main\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let member = |path, key| {
        [
            edge(file(path), package(key), AdapterEdgeKind::PackageMember),
            edge(package(key), file(path), AdapterEdgeKind::PackageMember),
        ]
    };
    let mut expected = BTreeSet::from([import(main, package("go:lib"))]);
    expected.extend(member(main, "go:."));
    expected.extend(member(lib, "go:lib"));
    expected.extend(member("secret/secret.go", "go:secret"));
    assert_eq!(result.edges, expected);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        [main]
    );
    for ignored in [
        "lib/_scratch.go",
        "lib/.hidden.go",
        "lib/_scratch_test.go",
        "_main.go",
        ".main.go",
        "_tools/gen.go",
    ] {
        assert!(!is_go_input(ignored), "{ignored}");
        assert!(!result.analyzed_files.contains(ignored), "{ignored}");
    }
    assert!(result.gaps.is_empty());
}

#[test]
fn python_imports_prefer_a_package_over_a_same_named_module_file() {
    let entry = "main.py";
    let (files, tracked) = snapshot(&[
        (entry, "import pkg\n"),
        ("pkg.py", ""),
        ("pkg/__init__.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([import(entry, file("pkg/__init__.py"))])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn go_modules_sharing_a_module_path_keep_their_packages_apart() {
    let (a, b, c) = ("a/main.go", "b/main.go", "c/main.go");
    let sources = [
        ("a/go.mod", "module example.com/app\n"),
        ("b/go.mod", "module example.com/app\n"),
        ("c/go.mod", "module example.com/tool\n"),
        (a, "package main\n\nimport \"example.com/app/lib\"\n"),
        (b, "package main\n\nimport \"example.com/app/lib\"\n"),
        (c, "package main\n\nimport \"example.com/app/lib\"\n"),
        ("a/lib/lib.go", "package lib\n"),
        ("b/lib/lib.go", "package lib\n"),
    ];
    let member = |path, key| {
        [
            edge(file(path), package(key), AdapterEdgeKind::PackageMember),
            edge(package(key), file(path), AdapterEdgeKind::PackageMember),
        ]
    };
    let mut expected = BTreeSet::from([
        import(a, package("go:a/lib")),
        import(b, package("go:b/lib")),
    ]);
    expected.extend(member(a, "go:a"));
    expected.extend(member(b, "go:b"));
    expected.extend(member(c, "go:c"));
    expected.extend(member("a/lib/lib.go", "go:a/lib"));
    expected.extend(member("b/lib/lib.go", "go:b/lib"));

    let (files, tracked) = snapshot(&sources);
    let standalone = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    let mut standalone_expected = expected.clone();
    standalone_expected.insert(import(c, external("example.com/app/lib")));
    assert_eq!(standalone.edges, standalone_expected);
    assert!(standalone.gaps.is_empty());

    let mut workspace_sources = sources.to_vec();
    workspace_sources.push(("go.work", "use (\n\t./a\n\t./b\n\t./c\n)\n"));
    let (files, tracked) = snapshot(&workspace_sources);
    let workspace = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(workspace.edges, expected);
    assert_eq!(
        workspace.gaps,
        BTreeSet::from([gap(
            c,
            "ambiguous Go package import: example.com/app/lib matches modules in a, b"
        )])
    );
}

#[test]
fn python_imports_resolve_parent_packages_before_their_children() {
    let entry = "main.py";
    let (files, tracked) = snapshot(&[
        (
            "pyproject.toml",
            "[tool.setuptools.packages.find]\nwhere = [\"src\"]\n",
        ),
        (entry, "import pkg.child\n"),
        ("src/pkg/child.py", ""),
        ("pkg/__init__.py", ""),
        ("pkg/child.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(entry, file("pkg/__init__.py")),
            import(entry, file("pkg/child.py")),
        ])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn go_imports_prefer_the_most_specific_workspace_module() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "use (\n\t.\n\t./modules/lib\n)\n"),
        ("go.mod", "module example.com/app\n"),
        ("modules/lib/go.mod", "module example.com/app/lib\n"),
        (entry, "package main\n\nimport \"example.com/app/lib\"\n"),
        ("modules/lib/lib.go", "package lib\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(
        result
            .edges
            .contains(&import(entry, package("go:modules/lib")))
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn python_package_entry_points_run_their_enclosing_initializers() {
    let entry = "app/pkg/__main__.py";
    let (files, tracked) = snapshot(&[
        (entry, ""),
        ("app/pkg/__init__.py", "from . import boot\n"),
        ("app/pkg/boot.py", ""),
        ("app/__init__.py", ""),
        ("tools/__main__.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        result.edges,
        BTreeSet::from([
            import(entry, file("app/pkg/__init__.py")),
            import(entry, file("app/__init__.py")),
            import("app/pkg/__init__.py", file("app/pkg/boot.py")),
        ])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn python_script_imports_shadowed_by_a_search_root_are_uncertain() {
    let script = "scripts/main.py";
    let (files, tracked) = snapshot(&[
        (script, "import helper\n"),
        ("scripts/helper.py", ""),
        ("helper.py", ""),
    ]);

    let result = analyze_python(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(result.edges.is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            script,
            "Python import helper resolves to scripts/helper.py when scripts/main.py runs directly as a script and to helper.py otherwise"
        )])
    );
}

#[test]
fn go_replacements_apply_only_to_their_required_version() {
    let cases = [
        (
            "require example.com/dep v1.2.0\nreplace example.com/dep v1.0.0 => ./local\n",
            None,
        ),
        (
            "require example.com/dep v1.2.0\nreplace example.com/dep => ./local\n",
            Some("go:local"),
        ),
        (
            "require (\n\texample.com/dep v1.0.0 // indirect\n)\nreplace (\n\texample.com/dep v1.0.0 => ./local\n)\n",
            Some("go:local"),
        ),
    ];
    for (directives, target) in cases {
        let entry = "main.go";
        let go_mod = format!("module example.com/app\n{directives}");
        let (files, tracked) = snapshot(&[
            ("go.mod", &go_mod),
            (entry, "package main\n\nimport \"example.com/dep\"\n"),
            ("local/dep.go", "package dep\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        let imports = result
            .edges
            .iter()
            .filter(|edge| edge.kind == AdapterEdgeKind::Import)
            .cloned()
            .collect::<BTreeSet<_>>();
        let expected = match target {
            Some(key) => import(entry, package(key)),
            None => import(entry, external("example.com/dep")),
        };
        assert_eq!(imports, BTreeSet::from([expected]), "{directives}");
        assert!(result.gaps.is_empty(), "{directives}");
    }
}

#[test]
fn go_version_constrained_replacements_without_a_requirement_are_uncertain() {
    let entry = "main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.mod",
            "module example.com/app\nreplace example.com/dep v1.0.0 => ./local\n",
        ),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("local/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(
        result
            .edges
            .iter()
            .all(|edge| edge.kind != AdapterEdgeKind::Import)
    );
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/dep v1.0.0 applies only if that version is selected; go.mod does not require it"
        )])
    );
}

pub(crate) fn go_imports_of(result: &AdapterResult) -> BTreeSet<AdapterEdge> {
    result
        .edges
        .iter()
        .filter(|edge| edge.kind == AdapterEdgeKind::Import)
        .cloned()
        .collect()
}

#[test]
fn go_workspace_modules_take_precedence_over_module_replacements() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        ("go.work", "go 1.22\n\nuse (\n\t./a\n\t\"./b/\"\n)\n"),
        (
            "a/go.mod",
            "module example.com/a\n\nreplace example.com/b => ./old\n",
        ),
        (entry, "package main\n\nimport \"example.com/b\"\n"),
        ("a/old/dep.go", "package b\n"),
        ("b/go.mod", "module example.com/b\n"),
        ("b/b.go", "package b\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([import(entry, package("go:b"))])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn go_module_replacements_apply_outside_workspace_members() {
    let (member, outsider) = ("a/main.go", "c/main.go");
    let (files, tracked) = snapshot(&[
        ("go.work", "use ./a\nuse ./b\n"),
        (
            "a/go.mod",
            "module example.com/a\nreplace example.com/dep => ./local\n",
        ),
        (member, "package main\n\nimport \"example.com/dep\"\n"),
        ("a/local/dep.go", "package dep\n"),
        ("b/go.mod", "module example.com/b\n"),
        (
            "c/go.mod",
            "module example.com/c\nreplace example.com/b => ./old\n",
        ),
        (outsider, "package main\n\nimport \"example.com/b\"\n"),
        ("c/old/b.go", "package b\n"),
        ("b/b.go", "package b\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert_eq!(
        go_imports_of(&result),
        BTreeSet::from([
            import(member, package("go:a/local")),
            import(outsider, package("go:c/old")),
        ])
    );
    assert!(result.gaps.is_empty());
}

#[test]
fn go_work_replacements_at_all_versions_take_precedence_over_workspace_modules() {
    let cases = [
        ("replace example.com/b => ./fork\n", Some("go:fork")),
        (
            "replace (\n\texample.com/b v1.0.0 => ./fork\n)\n",
            Some("go:b"),
        ),
        ("replace example.com/b v2.0.0 => ./fork\n", Some("go:b")),
    ];
    for (directives, target) in cases {
        let entry = "a/main.go";
        let go_work = format!("use (\n\t./a\n\t./b\n)\n{directives}");
        let (files, tracked) = snapshot(&[
            ("go.work", &go_work),
            (
                "a/go.mod",
                "module example.com/a\nrequire example.com/b v1.0.0\n",
            ),
            (entry, "package main\n\nimport \"example.com/b\"\n"),
            ("b/go.mod", "module example.com/b\n"),
            ("b/b.go", "package b\n"),
            ("fork/b.go", "package b\n"),
        ]);

        let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

        let expected = target.map(|key| import(entry, package(key)));
        assert_eq!(
            go_imports_of(&result),
            expected.into_iter().collect(),
            "{directives}"
        );
        assert!(result.gaps.is_empty(), "{directives}");
    }
}

#[test]
fn go_workspace_version_constrained_replacements_without_a_requirement_are_uncertain() {
    let entry = "a/main.go";
    let (files, tracked) = snapshot(&[
        (
            "go.work",
            "use ./a\nreplace example.com/dep v1.0.0 => ./fork\n",
        ),
        ("a/go.mod", "module example.com/a\n"),
        (entry, "package main\n\nimport \"example.com/dep\"\n"),
        ("fork/dep.go", "package dep\n"),
    ]);

    let result = analyze_go(&files, &tracked, MAX_ADAPTER_EDGES);

    assert!(go_imports_of(&result).is_empty());
    assert_eq!(
        result.gaps,
        BTreeSet::from([gap(
            entry,
            "version-constrained Go replace directive for example.com/dep v1.0.0 applies only if that version is selected; no workspace module requires it"
        )])
    );
}

#[test]
fn go_work_files_are_inputs_and_report_missing_content() {
    assert!(is_go_input("go.work"));
    assert!(is_go_input("services/go.work"));
    assert!(!is_go_input("testdata/go.work"));
    assert!(!is_go_input(".cache/go.work"));
    let result = analyze_go(
        &[unmaterialized("go.work")],
        &BTreeSet::new(),
        MAX_ADAPTER_EDGES,
    );

    assert_eq!(
        result.gaps,
        BTreeSet::from([gap("go.work", "go.work content is not materialized")])
    );
}
