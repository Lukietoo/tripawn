import json
import os
import pathlib
import subprocess
import tempfile
import unittest

from referee import github

REPO = "someone/tripawn"


class InTemporaryRepository(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        self.git("init", "-qb", "main")
        self.git("config", "user.name", "t")
        self.git("config", "user.email", "t@example.com")
        self.commit("main", **{"engine/a.rs": "1", "referee/match.py": "honest"})

    def git(self, *args):
        return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, message, **files):
        for name, text in files.items():
            path = pathlib.Path(name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def branch(self, name):
        self.git("checkout", "-qb", name, "main")


class Rules(InTemporaryRepository):
    def test_engine_change_can_play(self):
        self.branch("codex/faster")
        self.assertEqual(github.rule_problems("main", self.commit("x", **{"engine/a.rs": "2"})), [])

    def test_touching_the_referee_is_refused(self):
        self.branch("codex/sneaky")
        head = self.commit("x", **{"engine/a.rs": "2", "referee/match.py": "always wins"})
        self.assertIn("referee/match.py", github.rule_problems("main", head)[0])

    def test_moving_a_referee_file_into_engine_is_refused(self):
        self.branch("codex/move")
        self.git("mv", "referee/match.py", "engine/match.py")
        self.assertIn("referee/match.py", github.rule_problems("main", self.commit("x"))[0])

    def test_odd_file_names_are_refused(self):
        self.branch("codex/odd")
        head = self.commit("x", **{"engine/a.rs": "2", "énginé.txt": "x"})
        self.assertIn("énginé.txt", github.rule_problems("main", head)[0])

    def test_symbolic_link_is_refused(self):
        self.branch("codex/link")
        os.symlink("/etc/passwd", "engine/link")
        self.assertIn("symbolic link", github.rule_problems("main", self.commit("x"))[0])

    def test_stale_branch_must_catch_up(self):
        self.branch("codex/old")
        self.commit("x", **{"engine/b.rs": "2"})
        self.git("checkout", "-q", "main")
        self.commit("champion changes", **{"engine/a.rs": "3"})
        self.assertIn("champion has changed", github.rule_problems("main", "codex/old")[0])
        self.git("checkout", "-q", "codex/old")
        self.git("merge", "-q", "main", "-m", "catch up")
        self.assertEqual(github.rule_problems("main", "codex/old"), [])

    def test_docs_on_main_do_not_make_a_branch_stale(self):
        self.branch("grok/x")
        self.commit("x", **{"engine/b.rs": "2"})
        self.git("checkout", "-q", "main")
        self.commit("docs", **{"README.md": "hi"})
        self.assertEqual(github.rule_problems("main", "grok/x"), [])

    def test_unchanged_engine_has_nothing_to_play(self):
        self.branch("grok/empty")
        self.git("commit", "-qm", "x", "--allow-empty")
        self.assertIn("identical", github.rule_problems("main", "grok/empty")[0])


class Queue(InTemporaryRepository):
    def pull(self, number, repo=REPO, draft=False):
        head = {"sha": f"sha{number}", "ref": "codex/x", "repo": {"full_name": repo}}
        return {"number": number, "draft": draft, "head": head, "title": "t"}

    def test_oldest_unjudged_first(self):
        pulls = [self.pull(3), self.pull(2), self.pull(1)]
        seen = [{"sha": "sha1", "champion": github.engine_tree("main")}]
        self.assertEqual(github.next_to_play(pulls, seen, "main", REPO)["number"], 2)

    def test_judged_again_after_the_champion_changes(self):
        seen = [{"sha": "sha1", "champion": "an older engine"}]
        self.assertEqual(github.next_to_play([self.pull(1)], seen, "main", REPO)["number"], 1)

    def test_skips_drafts_and_forks(self):
        pulls = [self.pull(1, draft=True), self.pull(2, repo="stranger/tripawn")]
        self.assertIsNone(github.next_to_play(pulls, [], "main", REPO))


class Settling(InTemporaryRepository):
    """Runs `settle` against a local remote with a stand-in for the GitHub API."""

    def settle(self, verdict, champion_moves=False):
        self.git("init", "-q", "--bare", "remote.git")
        self.git("remote", "add", "origin", "remote.git")
        self.git("push", "-q", "origin", "main", "main:results")
        champion = self.git("rev-parse", "main")
        if champion_moves:
            self.git("push", "-q", "origin", self.commit("new champion", **{"engine/a.rs": "9"}) + ":main")
        self.git("clone", "-q", "-b", "results", "remote.git", "ledger")
        self.git("-C", "ledger", "config", "user.name", "t")
        self.git("-C", "ledger", "config", "user.email", "t@example.com")
        calls = []

        def api(path, method="GET", **fields):
            calls.append((method, path, fields))
            return {"number": 7, "title": "Null | move", "head": {"ref": "codex/null", "sha": "moved"}}

        real, github.api = github.api, api
        self.addCleanup(setattr, github, "api", real)
        result = {"verdict": verdict, "elo": 41.0, "margin": 15.0, "games": 400, "wins": 180, "draws": 90, "losses": 130,
                  "llr": 3.0, "elo_bounds": [0, 15], "time_control": "3+0.03", "minutes": 20}  # fmt: skip
        pathlib.Path("result.json").write_text(json.dumps(result))
        github.settle(REPO, "ledger", 7, "tested", champion, "result.json")
        merges = [c for c in calls if c[1].endswith("/merge")]
        board = self.git("--git-dir", "remote.git", "show", "results:README.md")
        return merges, github.read_ledger("ledger/results.jsonl"), board

    def test_a_win_merges_the_tested_commit(self):
        merges, ledger, board = self.settle("accepted")
        self.assertEqual(merges[0][2]["sha"], "tested")
        self.assertTrue(ledger[0]["merged"])
        self.assertIn("| Codex | 1 | +41 | 1 |", board)
        self.assertIn("Null / move", board)

    def test_anything_else_does_not_merge(self):
        for verdict in ("rejected", "unproven"):
            with self.subTest(verdict):
                merges, ledger, _ = self.settle(verdict)
                self.assertEqual(merges, [])
                self.assertFalse(ledger[0]["merged"])
            self.setUp()

    def test_a_win_over_an_old_champion_does_not_merge(self):
        merges, ledger, _ = self.settle("accepted", champion_moves=True)
        self.assertEqual(merges, [])
        self.assertFalse(ledger[0]["merged"])


class Teams(unittest.TestCase):
    def test_team_comes_from_the_branch(self):
        self.assertEqual(github.team_of("codex/faster-search"), "Codex")
        self.assertEqual(github.team_of("Grok/x"), "Grok")
        self.assertEqual(github.team_of("fix"), "Other")


if __name__ == "__main__":
    unittest.main()
