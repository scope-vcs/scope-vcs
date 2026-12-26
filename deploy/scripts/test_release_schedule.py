import json
import unittest
from datetime import datetime
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

from deploy.scripts.release_schedule import release_due


class ReleaseScheduleTest(unittest.TestCase):
    @patch("subprocess.check_output")
    def test_fallback_recovers_a_missing_release_without_repeating_a_started_one(self, gh):
        now = datetime.fromisoformat("2026-12-14T16:11:00Z")
        fallback = {"run_number": 207, "conclusion": None}
        earlier = {"run_number": 206, "html_url": "release/206"}
        for conclusion, due in [(None, False), ("success", False), ("failure", False), ("cancelled", True)]:
            with self.subTest(conclusion=conclusion):
                gh.return_value = json.dumps({"workflow_runs": [fallback, dict(earlier, conclusion=conclusion)]})
                self.assertEqual(release_due(now, 207), due)
        gh.return_value = json.dumps({"workflow_runs": [fallback]})
        self.assertTrue(release_due(now, 207))

    @patch("subprocess.check_output", return_value='{"workflow_runs":[]}')
    def test_independent_timer_uses_chicago_slots_across_daylight_saving(self, gh):
        for timestamp, start in [
            ("2026-12-14T16:00:00Z", "2026-12-14T16:00:00Z"),
            ("2026-07-13T21:25:00Z", "2026-07-13T21:00:00Z"),
            ("2026-12-12T16:25:00Z", "2026-12-12T16:00:00Z"),
            ("2026-12-13T22:11:00Z", "2026-12-13T22:00:00Z"),
        ]:
            self.assertTrue(release_due(datetime.fromisoformat(timestamp)))
            query = parse_qs(urlsplit(gh.call_args.args[0][-1]).query)
            self.assertEqual(query["created"], [f">={start}"])
        self.assertFalse(release_due(datetime.fromisoformat("2026-12-14T15:59:59Z")))
