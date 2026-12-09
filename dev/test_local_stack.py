from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
HELPER = ROOT / "dev/local-process.py"
STACK = """
set -euo pipefail
STATE_DIR="$ROOT/.tmp/local-dev"
WITH_MEDIA="${WITH_MEDIA:-1}"
port_owner() {
  if [[ " $BUSY_PORTS " == *" $1 "* ]]; then
    echo 1
  fi
}
start_service() {
  setsid sleep 60 > /dev/null 2>&1 &
  python3 "$ROOT/dev/local-process.py" record "$STATE_DIR/$1.pid" "$!"
}
source "$STACK_SCRIPT"
tailnet_host() {
  echo "${TAILNET_HOST:-}"
}
tailscale() {
  echo "$ROOT: tailscale $*" >> "$TAILSCALE_LOG"
}
local_database_url() {
  echo "${TEST_DATABASE_URL:-postgres://scope@127.0.0.1/scope_dev}"
}
run_on_configured_database() {
  echo "$ROOT: $1" >> "$DATABASE_LOG"
}
use_slot "$(recorded_slot)"
case "$ACTION" in
  claim)
    claim_isolated_slot
    echo "$SLOT $WEB_PORT $API_PORT"
    ;;
  slot) echo "$SLOT" ;;
  database) isolated_database url ;;
esac
"""


class LocalStackClaimTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="scope-local-stack-")
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name)
        self.runtime = self.path / "runtime"
        self.database_log = self.path / "database.log"
        self.tailscale_log = self.path / "tailscale.log"

    def worktree(self, name):
        root = self.path / name
        (root / "dev").mkdir(parents=True)
        (root / "dev/local-process.py").symlink_to(HELPER)
        self.addCleanup(self.stop_expiry, root)
        return root

    def stop_expiry(self, root):
        subprocess.run(["python3", str(HELPER), "stop", str(root / ".tmp/local-dev/expiry.pid")],
                       check=True, capture_output=True)

    def run_stack(self, action, root, busy_ports="", **env):
        return subprocess.run(
            ["bash", "-c", STACK], capture_output=True, text=True, timeout=30,
            env={"PATH": "/usr/bin:/bin", "ROOT": str(root), "ACTION": action, "BUSY_PORTS": busy_ports,
                 "DATABASE_LOG": str(self.database_log), "TAILSCALE_LOG": str(self.tailscale_log),
                 "XDG_RUNTIME_DIR": str(self.runtime),
                 "STACK_SCRIPT": str(ROOT / "dev/local-stack.sh"), **env})

    def claim(self, root, busy_ports="", **env):
        return self.run_stack("claim", root, busy_ports, **env)

    def claimed(self, root, busy_ports="", **env):
        result = self.claim(root, busy_ports, **env)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.strip()

    def test_claim_skips_a_slot_whose_ports_are_taken(self):
        first = self.worktree("first")

        self.assertEqual(self.claimed(first, busy_ports="8090"), "2 3020 8100")
        self.assertEqual((self.runtime / "scope-dev-stacks/slot-2").read_text().strip(), str(first))
        self.assertEqual((first / ".tmp/local-dev/slot").read_text().strip(), "2")

    def test_isolated_database_replaces_the_name_and_refuses_target_overrides(self):
        root = self.worktree("database")
        self.claimed(root)

        def database(url):
            return self.run_stack("database", root, TEST_DATABASE_URL=url)

        allowed = database("postgres://scope:secret@localhost:5432/scope_dev?sslmode=disable")
        self.assertEqual(allowed.stdout.strip(),
                         "postgres://scope:secret@localhost:5432/scope_dev_stack1?sslmode=disable")
        for url in ["postgres://localhost/scope_dev?host=db.example.net",
                    "postgres://localhost/scope_dev?hostaddr=10.0.0.5",
                    "postgres://localhost/scope_dev?dbname=scope_test",
                    "postgres://localhost/scope_dev?service=remote",
                    "postgres://db.example.net/scope_dev",
                    "postgres://localhost/scope_dev_" + "x" * 47]:
            result = database(url)
            self.assertNotEqual(result.returncode, 0, url)
            self.assertEqual(result.stdout, "", url)

    def test_a_reclaimed_slot_no_longer_targets_the_stale_checkout(self):
        stale, replacement = self.worktree("stale"), self.worktree("replacement")
        self.claimed(stale)
        self.stop_expiry(stale)
        self.claimed(replacement)

        self.assertEqual(self.run_stack("slot", stale).stdout.strip(), "0")
        self.assertEqual(self.run_stack("slot", replacement).stdout.strip(), "1")

    def test_live_claims_are_kept_and_a_claim_without_its_expiry_is_reclaimed(self):
        first, second, third = self.worktree("first"), self.worktree("second"), self.worktree("third")

        self.assertEqual(self.claimed(first), "1 3010 8090")
        self.assertEqual(self.claimed(second), "2 3020 8100")
        self.stop_expiry(first)

        self.assertEqual(self.claimed(third), "1 3010 8090")
        self.assertEqual((self.runtime / "scope-dev-stacks/slot-1").read_text().strip(), str(third))


class DotenvValueTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="scope-dotenv-value-")
        self.addCleanup(temp.cleanup)
        self.env_file = Path(temp.name) / ".env.local"

    def read_value(self, content, key):
        self.env_file.write_bytes(content.encode("utf-8"))
        result = subprocess.run(
            ["bash", "-c", 'source "$1"; read_dotenv_value "$2" "$3"', "dotenv",
             str(ROOT / "dev/dotenv.sh"), str(self.env_file), key],
            check=True, capture_output=True, text=True,
        )
        return result.stdout.removesuffix("\n")

    def test_unquoted_values_strip_inline_comments_and_surrounding_whitespace(self):
        content = (
            "CLERK_SECRET_KEY=sk_test_example # local development key\n"
            "NO_SPACE=sk_test_example#comment\n"
            "SPACED=   hello world   # trailing comment\n"
            "EMPTY_WITH_COMMENT= # only comment\n"
        )

        self.assertEqual(self.read_value(content, "CLERK_SECRET_KEY"), "sk_test_example")
        self.assertEqual(self.read_value(content, "NO_SPACE"), "sk_test_example")
        self.assertEqual(self.read_value(content, "SPACED"), "hello world")
        self.assertEqual(self.read_value(content, "EMPTY_WITH_COMMENT"), "")

    def test_export_prefix_and_crlf_line_endings_are_parsed(self):
        content = "export CLERK_SECRET_KEY=sk_test_exported # local key\r\n"

        self.assertEqual(self.read_value(content, "CLERK_SECRET_KEY"), "sk_test_exported")


if __name__ == "__main__":
    unittest.main()
