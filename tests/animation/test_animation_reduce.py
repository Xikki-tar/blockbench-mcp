import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class ReductionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.bb = Blockbench(self.root, self.root / "offline.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.args = dict(source="long.animation.json", animation="drift", out="view.animation.json")

    def save_clip(self, bones):
        clip = dict(loop=True, animation_length=16, bones=bones)
        content = dict(format_version="1.8.0", animations=dict(drift=clip, untouched=clip))
        self.bb.call("model_save", model=content, out=self.args["source"])
        return (self.root / self.args["source"]).read_bytes()

    def test_linear_keys(self):
        position = {str(i): {"vector": [i, 0, 0]} for i in reversed(range(17))}
        rotation = {str(i): [0, 45 * i, 0] for i in range(17)}
        scale = {str(i): 1 + (0.004 if i % 2 else 0) for i in range(17)}
        keys = dict(position=position, rotation=rotation, scale=scale)
        original = self.save_clip(dict(frame=keys, emitter=keys))
        result = self.bb.call("animation_reduce", **self.args, position=0, rotation=0, scale=0.005,
                              preserve=["emitter"])
        self.assertIn("animation_reduce", self.bb.call("status")["offline"])
        self.assertEqual(result["input_keys"], 102)
        self.assertEqual(result["removed"] + result["keyframes"], 102)
        self.assertAlmostEqual(result["max_error"]["scale"], 0.004)
        self.assertEqual(result["skipped_channels"], 0)
        data = self.bb.call("model_read", source=result["file"])["model"]["animations"]
        self.assertEqual(data["untouched"], json.loads(original)["animations"]["untouched"])
        self.assertEqual(data["drift"]["bones"]["emitter"], keys)
        frame = data["drift"]["bones"]["frame"]
        self.assertEqual(set(frame["position"]), {"0", "16"})
        self.assertEqual(set(frame["scale"]), {"0", "16"})
        angles = [frame["rotation"][t][1] for t in sorted(frame["rotation"], key=float)]
        self.assertEqual((angles[0], angles[-1]), (0, 720))
        self.assertTrue(all(0 < b - a < 180 for a, b in zip(angles, angles[1:])))
        self.assertEqual((self.root / self.args["source"]).read_bytes(), original)
        with self.assertRaises(RuntimeError):
            self.bb.call("animation_reduce", **self.args, position=0)

    def test_turn_reversal(self):
        rotation = {}
        for i in reversed(range(17)):
            angle = 45 * min(i, 16 - i)
            rotation[str(i)] = [angle, -angle, 10]
        self.save_clip(dict(frame=dict(rotation=rotation)))
        result = self.bb.call("animation_reduce", **self.args, rotation=720)
        self.assertGreater(result["removed"], 0)
        self.assertEqual(result["skipped_channels"], 0)
        clip = json.loads((self.root / result["file"]).read_bytes())["animations"]["drift"]
        keys = clip["bones"]["frame"]["rotation"]
        self.assertEqual(keys["8"], [360, -360, 10])
        self.assertEqual(keys["0"], keys["16"])
        for k in (0, 1):
            angles = [keys[t][k] for t in sorted(keys, key=float)]
            distances = [abs(b - a) for a, b in zip(angles, angles[1:])]
            self.assertEqual(sum(distances), 720)
            self.assertLess(max(distances), 180)

    def test_static_channels(self):
        static = dict(position=[1, 2, 3], rotation=[0, 0, 0], scale=1)
        vector = dict(position=dict(vector=[4, 5, 6], easing="linear", easingArgs=[1, 2]),
                      scale=dict(vector=0.25))
        bones = dict(still=static, other=vector, expression=dict(position=["q.time", 0, 1]))
        self.save_clip(bones)
        result = self.bb.call("animation_reduce", **self.args, position=0, scale=0, rotation=0)
        self.assertEqual((result["input_keys"], result["keyframes"], result["removed"]), (6, 6, 0))
        self.assertEqual(result["skipped_channels"], 1)
        clip = json.loads((self.root / result["file"]).read_bytes())["animations"]["drift"]
        self.assertEqual(clip["bones"], bones)

    def test_error_bounds(self):
        samples = {str(i / 16): [math.sin(i / 18), math.cos(i / 13), i / 500] for i in range(257)}
        self.save_clip(dict(moving=dict(position=samples, rotation=samples)))
        result = self.bb.call("animation_reduce", **self.args, position=0.008)
        bones = json.loads((self.root / result["file"]).read_bytes())["animations"]["drift"]["bones"]
        self.assertEqual(bones["moving"]["rotation"], samples)
        reduced = sorted((float(key), value) for key, value in bones["moving"]["position"].items())
        self.assertLess(len(reduced), len(samples) // 2)
        self.assertEqual((reduced[0][0], reduced[-1][0]), (0, 16))
        worst = 0
        for (start, a), (end, b) in zip(reduced, reduced[1:]):
            for i in range(round(16 * start) + 1, round(16 * end)):
                t = i / 16
                actual = samples[str(t)]
                for k in range(3):
                    value = a[k] + (b[k] - a[k]) * (t - start) / (end - start)
                    worst = max(worst, abs(actual[k] - value))
        self.assertAlmostEqual(worst, result["max_error"]["position"])
        self.assertLessEqual(worst, 0.008)

    def test_curves_untouched(self):
        zero = [0, 0, 0]
        tracks = [[0, 0, 0], dict(vector=zero, easing="linear"), dict(pre=zero, post=zero),
                  ["query.anim_time", 0, 0], dict(vector=zero, lerp_mode="catmullrom")]
        bones = {f"group_{i}": dict(position={"0": zero, "1": v, "16": zero}) for i, v in enumerate(tracks)}
        bones["alias"] = dict(position={"0": zero, "1.0": zero, "1": zero, "16": zero})
        self.save_clip(bones)
        result = self.bb.call("animation_reduce", **self.args, position=0.001)
        self.assertEqual((result["removed"], result["skipped_channels"]), (1, 5))
        bones["group_0"]["position"].pop("1")
        self.assertEqual(json.loads((self.root / result["file"]).read_bytes())["animations"]["drift"]["bones"], bones)

    def test_invalid_args(self):
        self.save_clip(dict(cube=dict(rotation={"0": [0, 0, 0], "16": [0, 360, 0]})))
        for change in ({}, dict(scale=-0.1), dict(position=0, preserve=["unknown"]),
                       dict(rotation=0, animation="missing"), dict(position=0, preserve=[False]),
                       dict(rotation=0, out="../bad.json"), dict(rotation=0, out="file.bbmodel")):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.bb.call("animation_reduce", **{**self.args, **change})
        self.assertFalse((self.root / self.args["out"]).exists())
