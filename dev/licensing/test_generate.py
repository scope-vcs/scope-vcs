import base64
import contextlib
import io
import json
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import generate


class LicensingChecks(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)
        root_patch = patch.object(generate, "ROOT", self.root)
        root_patch.start()
        self.addCleanup(root_patch.stop)

    def write(self, name, value):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(value.encode("utf-8"))

    def write_supplements(self, ecosystem, packages, reasons=None, inherited_reasons=None):
        self.write(f"legal/{ecosystem}-supplements.json", json.dumps(dict(
            packages=packages, reasons=reasons or {}, inherited_reasons=inherited_reasons or {})))

    def test_tampered_archive_fails_before_license_collection(self):
        self.write("web/vendor/package.tgz", "tampered archive")
        integrity = "sha256-" + base64.b64encode(bytes.fromhex(generate.digest(b"original archive"))).decode()
        with self.assertRaisesRegex(ValueError, "Archive checksum mismatch"):
            generate.archive(dict(name="package", version="1", url="file:vendor/package.tgz", integrity=integrity))

    def test_changed_lockfile_or_generator_input_invalidates_notice_check(self):
        files = {"Cargo.lock": "locked packages\n", "dev/licensing/generate.py": "audited generator\n",
            "legal/third-party-rust.txt": "license texts\n"}
        for path, content in files.items():
            self.write(path, content)
        for name in ["LICENSE", "NOTICE"]:
            self.write(name, name)
            self.write(f"web/public/{name}.txt", name)
        self.write("legal/dependency-inventory.json", json.dumps(dict(
            lockfiles={"Cargo.lock": generate.digest(files["Cargo.lock"].encode())},
            inputs={"dev/licensing/generate.py": generate.digest(files["dev/licensing/generate.py"].encode())},
            artifacts={"legal/third-party-rust.txt": generate.digest(files["legal/third-party-rust.txt"].encode())},
            packages=[])))
        with patch.object(generate, "input_files", return_value=["dev/licensing/generate.py"]):
            with contextlib.redirect_stdout(io.StringIO()):
                generate.check()
            for path, content in files.items():
                with self.subTest(path=path):
                    self.write(path, content + "changed")
                    with self.assertRaisesRegex(SystemExit, "Licensing artifacts are stale"):
                        generate.check()
                    self.write(path, content)

    def test_unreviewed_license_expression_fails(self):
        for ecosystem in ["rust", "web"]:
            self.write_supplements(ecosystem, {})
        self.write("legal/license-selections.json", "{}")
        self.write("legal/copied-sources.json", "[]")
        with self.assertRaisesRegex(ValueError, "Review new license expression"):
            generate.supplement([dict(ecosystem="rust", name="new-package", version="1", license="New-License")])

    def test_license_selection_distinguishes_mit_from_mit_zero(self):
        expression = "CC0-1.0 OR MIT-0 OR Apache-2.0"
        generate.validate_selections({expression: "MIT-0"})
        generate.validate_selections({expression: "Apache-2.0"})
        with self.assertRaisesRegex(ValueError, "not a declared alternative"):
            generate.validate_selections({expression: "MIT"})

    def test_license_selection_rejects_malformed_expressions(self):
        for expression in ["", "MIT OR", "MIT AND (Apache-2.0", "MIT)",
                "MIT & Apache-2.0", "MIT Apache-2.0", "MIT WITH", "(MIT) WITH LLVM-exception"]:
            with self.subTest(expression=expression), self.assertRaises(ValueError):
                generate.validate_selections({expression: expression})

    def test_rendered_notices_include_all_referenced_terms(self):
        terms = "Apache License\nVersion 2.0, January 2004\nTerms.\nEND OF TERMS AND CONDITIONS"
        documents = [dict(path="LICENSE", text="Copyright " + name + "\n" + terms) for name in ["Alice", "Bob"]]
        entries = [dict(ecosystem="rust", name="package-" + str(index), version="1", license="Apache-2.0",
            selected_license="Apache-2.0", url="https://example.invalid/source", documents=[document])
            for index, document in enumerate(documents)]
        rendered = generate.render(entries, "rust")
        self.assertEqual(rendered.count(terms), 1)
        for reference in re.findall(r"\[Shared terms ([a-f0-9]{64})\]", rendered):
            self.assertIn(f"--- shared terms {reference} ---\n{terms}", rendered)
        for name in ["Alice", "Bob"]:
            self.assertIn("Copyright " + name, rendered)

if __name__ == "__main__":
    unittest.main()
