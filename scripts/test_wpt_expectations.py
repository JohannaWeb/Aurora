"""Round-trip tests for sharded WPT expectations storage."""

from pathlib import Path
import tempfile
import unittest

import wpt_expectations


class TestWptExpectations(unittest.TestCase):
    def test_round_trip_matches_repo_shards(self) -> None:
        repo_dir = Path(__file__).resolve().parent.parent / "tests" / "wpt" / "expectations"
        loaded = wpt_expectations.load_expectations(repo_dir)
        self.assertGreater(len(loaded), 1000)

        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "expectations"
            wpt_expectations.save_expectations(out, loaded)
            reloaded = wpt_expectations.load_expectations(out)
            self.assertEqual(loaded, reloaded)
            for shard in out.glob("*.json"):
                line_count = len(shard.read_text(encoding="utf-8").splitlines())
                self.assertLessEqual(line_count, 400, f"{shard.name} exceeded 400 lines")


if __name__ == "__main__":
    unittest.main()
