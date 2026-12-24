import re
import unittest
from pathlib import Path

import yaml

RELEASE = Path(__file__).parents[2] / ".github/workflows/release.yml"
GATES = ("policy", "ops", "dependency-advisories")


class ReleaseWorkflowTest(unittest.TestCase):
    def test_nothing_is_attested_prepared_or_deployed_unless_every_gate_passed(self):
        jobs = yaml.safe_load(RELEASE.read_text())["jobs"]
        for name in ("cli-preparation", "release-preparation", "production-deploy"):
            condition = jobs[name]["if"]
            runs_after_failed_needs = re.search(r"\b(always|cancelled|failure)\(\)", condition)
            required = [part.strip() for part in condition.split("&&")]
            for gate in GATES:
                with self.subTest(job=name, gate=gate):
                    self.assertIn(gate, jobs[name]["needs"])
                    if runs_after_failed_needs:
                        self.assertIn(f"needs.{gate}.result == 'success'", required)
