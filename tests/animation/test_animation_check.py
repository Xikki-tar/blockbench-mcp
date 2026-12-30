import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class AnimationCheckTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.bb = Blockbench(root, root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.path = "test.animation.json"

    def save_clip(self, bones, **options):
        clip = {"loop": True, "animation_length": 12, "bones": bones, **options}
        self.bb.call("model_save", out=self.path, model={"animations": {"test": clip}})

    def test_complete_turns(self):
        self.save_clip({
            "shield": {"rotation": {"0": [1, 0, 0], "2": [1, 15, 20], "12": {"vector": [1, -360, 1080]}}},
            "base": {"position": [2, 1, 3], "rotation": {"vector": [0, 0, 5]}, "scale": 1},
        })
        result = self.bb.call("animation_check", source=self.path, animation="test")
        self.assertTrue(result["ok"], result["issues"])
        self.assertEqual((result["bones"], result["channels"], result["keyframes"]), (2, 4, 6))
        self.assertEqual(result["issue_count"], 0)
        self.assertFalse(result["truncated"])

    def test_discontinuous_channels(self):
        self.save_clip({"beam": {
            "position": {"0": [0, 0, 0], "12": [360, 0, 0]},
            "rotation": {"0": [0, 0, 0], "12": [0, 359, 0]},
            "scale": {"0": 1, "12": {"vector": [1, 1, 0.9]}},
        }})
        result = self.bb.call("animation_check", source=self.path, animation="test", limit=2)
        self.assertFalse(result["ok"])
        self.assertTrue(result["truncated"])
        self.assertEqual(result["issue_count"], 3)
        self.assertEqual([item["type"] for item in result["issues"]], ["seam", "seam"])

    def test_bad_keys(self):
        self.save_clip({
            "base": {"scale": {"-1": 1, "13": 1, "0": 1, "-0.0": 1, "NaN": 1}},
            "ring": {"position": {"0": [0, 0, 0], "6": {"vector": [0, "query.life_time", 0]}, "12": [0, 0, 0]}},
            "beam": {"rotation": {"0": {"pre": [0, 0, 0], "post": [0, 1, 0]}}},
        })
        result = self.bb.call("animation_check", source=self.path, animation="test")
        self.assertCountEqual([item["type"] for item in result["issues"]], [
            "invalid_time", "duplicate_time", "time_out_of_bounds", "time_out_of_bounds",
            "unsupported_value", "unsupported_value",
        ])

    def test_bad_clip(self):
        self.save_clip({}, loop=False, animation_length=0)
        result = self.bb.call("animation_check", source=self.path, animation="test")
        self.assertCountEqual([item["type"] for item in result["issues"]],
                              ["non_looping", "invalid_duration", "missing_bones"])
        for limit in (0, 101):
            with self.subTest(limit=limit), self.assertRaises(RuntimeError):
                self.bb.call("animation_check", source=self.path, animation="test", limit=limit)
        with self.assertRaises(RuntimeError):
            self.bb.call("animation_check", source=self.path, animation="unknown")
