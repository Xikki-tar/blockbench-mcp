import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


def channel(length, middle, end):
    return {
        "0": {"vector": [0, 0, 0]},
        str(length / 2): {"vector": middle},
        str(length): {"vector": end},
    }


class AnimationSyncTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.short = {"animation_length": 7.68, "loop": True, "bones": {
            "ray": {"position": channel(7.68, [1, 0, 4], [0, 0, 0]),
                    "rotation": channel(7.68, [0, -180, 540], [0, -360, 1080])}
        }}
        self.long = {"animation_length": 15.36, "loop": True, "bones": {
            "shield": {"rotation": channel(15.36, [0, -180, 0], [0, -360, 0])}
        }}
        self.args = dict(source="pulse.animation.json", animation="pulse",
                         overlay="spin.animation.json", clip="spin", out="combined.animation.json")

    def combine(self, **args):
        for name, clip in (("pulse", self.short), ("spin", self.long)):
            path = self.root / f"{name}.animation.json"
            path.write_text(json.dumps({"format_version": "1.8.0", "animations": {name: clip}}))
        return self.bb.call("animation_sync", **{**self.args, **args})

    def test_continuous_turn(self):
        report = self.combine()
        self.assertEqual((report["source_repeats"], report["overlay_repeats"]), (2, 1))
        self.assertEqual((report["bones"], report["keyframes"]), (2, 13))
        self.assertEqual(report["animation_length"], 15.36)
        result = self.bb.call("model_read", source=report["file"])["model"]
        self.assertEqual(list(result["animations"]), ["pulse"])
        clip = result["animations"]["pulse"]
        self.assertTrue(clip["loop"])
        self.assertEqual(clip["animation_length"], 15.36)
        angles = {float(t): k["vector"] for t, k in clip["bones"]["ray"]["rotation"].items()}
        self.assertEqual(angles, {0: [0, 0, 0], 3.84: [0, -180, 540], 7.68: [0, -360, 1080],
                                  11.52: [0, -540, 1620], 15.36: [0, -720, 2160]})
        offsets = {float(t): k["vector"] for t, k in clip["bones"]["ray"]["position"].items()}
        self.assertEqual(offsets[3.84], offsets[11.52])
        self.assertEqual(offsets[0], offsets[7.68])
        self.assertEqual(len(clip["bones"]["shield"]["rotation"]), 3)
        original = (self.root / report["file"]).read_bytes()
        with self.assertRaises(RuntimeError):
            self.combine()
        self.assertEqual((self.root / report["file"]).read_bytes(), original)

    def test_reverse_and_shared_bone(self):
        self.long["bones"] = {"ray": {"scale": channel(15.36, [1, 1, 1], [0, 0, 0])}}
        report = self.combine(source=self.args["overlay"], animation="spin",
                              overlay=self.args["source"], clip="pulse")
        self.assertEqual((report["source_repeats"], report["overlay_repeats"]), (1, 2))
        model = self.bb.call("model_read", source=report["file"])["model"]
        self.assertEqual(set(model["animations"]["spin"]["bones"]["ray"]), {"position", "rotation", "scale"})

    def test_tolerance_and_paths(self):
        destination = "new/folder/test.animation.json"
        channels = self.short["bones"]["ray"]
        channels["rotation"]["7.68"]["vector"][2] += 9e-6
        channels["position"]["7.68"]["vector"][2] += 9e-6
        report = self.combine(out=destination)
        self.assertEqual(report["file"], destination)
        self.assertTrue((self.root / destination).is_file())
        (self.root / "alias").symlink_to(self.root / "new")
        for path in ("alias/invalid.json", "new/../invalid.json", "invalid.png", str(self.root / "invalid.json")):
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                self.combine(out=path)
        self.assertFalse((self.root / "new/invalid.json").exists())
        self.assertFalse((self.root / "invalid.json").exists())
        channels["rotation"]["7.68"]["vector"][2] += 2e-6
        with self.assertRaises(RuntimeError):
            self.combine(out="untouched/error.json")
        self.assertFalse((self.root / "untouched").exists())

    def test_numeric_keys(self):
        self.short["animation_length"] = 0.1
        self.long["animation_length"] = 0.3
        self.short["bones"] = {"point": {"scale": {"0": 1, "0.05": 2, "0.1": 1}}}
        self.long["bones"] = {"shield": {"rotation": {"0": [0, 0, 0], "0.3": [0, 360, 0]}}}
        report = self.combine()
        self.assertEqual(report["source_repeats"], 3)
        model = self.bb.call("model_read", source=report["file"])["model"]
        keys = model["animations"]["pulse"]["bones"]["point"]["scale"]
        self.assertEqual(sorted(map(float, keys)), [0, 0.05, 0.1, 0.15, 0.2, 0.25, 0.3])
        self.assertEqual([key["vector"] for key in keys.values()].count([2, 2, 2]), 3)

    def test_invalid_clips(self):
        invalid = [
            {"loop": False}, {"animation_length": 0}, {"animation_length": 10.1},
            {"sound_effects": {}}, {"bones": {}},
            {"bones": {"ray": self.long["bones"]["shield"]}},
            {"bones": {"shield": {"position": channel(15.36, [0, 1, 2], [0, 0, 1])}}},
            {"bones": {"shield": {"rotation": channel(15.36, [0, 180, 0], [0, 359, 0])}}},
            {"bones": {"shield": {"scale": channel(15.36, [0, 1, 2], [1, 1, 1])}}},
            {"bones": {"shield": {"rotation": {"0": {"vector": [0, 0, 0]}}}}},
            {"bones": {"shield": {"rotation": {"0": {"vector": [0, 0, 0], "easing": "step"},
                                               "15.36": [0, 360, 0]}}}},
            {"bones": {"shield": {"rotation": channel(15.36, ["expression", 1, 2], [0, 0, 0])}}},
            {"bones": {"shield": {"rotation": {**channel(15.36, [0, 0, 0], [0, 0, 0]),
                                               "0.0": {"vector": [0, 0, 0]}}}}},
            {"bones": {"shield": {"rotation": channel(15.36, [0, 0, 0], [0, 0, 0]),
                                  "unknown": {}}}},
        ]
        original = self.long
        for item in invalid:
            with self.subTest(item=item):
                self.long = {**original, **item}
                with self.assertRaises(RuntimeError):
                    self.combine()
                self.assertFalse((self.root / self.args["out"]).exists())
        self.long = original
        with self.assertRaises(RuntimeError):
            self.combine(out="../outside.json")
        self.short["animation_length"] = 0.00001
        with self.assertRaises(RuntimeError):
            self.combine()
        self.assertFalse((self.root / self.args["out"]).exists())
