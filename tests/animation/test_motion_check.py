import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class MotionTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.cube = dict(origin=[-3, -0.5, -0.5], size=[2, 1, 1], pivot=[-2, 0, 0])
        self.bones = [dict(name="root"), dict(name="tip", parent="root", pivot=[-2, 0, 0], cubes=[self.cube])]
        self.clip = dict(animation_length=1, bones={
            "root": dict(rotation={"0": [0, 0, 0], "1": [0, 0, 360]})
        })
        self.points = [dict(bone="root"), dict(bone="tip"),
                       dict(bone="tip", cube=0, offset=[0.5, 0, 0]), dict(position=[3, 0, 0])]
        self.args = dict(source="model.geo.json", animations="clip.json", animation="move", points=self.points)
        self.save_scene()

    def save_scene(self):
        model = {"minecraft:geometry": [{"bones": self.bones}]}
        (self.root / "model.geo.json").write_text(json.dumps(model))
        (self.root / "clip.json").write_text(json.dumps(dict(animations={"move": self.clip})))

    def check(self, **args):
        return self.bb.call("motion_check", **(self.args | args))

    def test_circle(self):
        pairs = [dict(a=0, b=1, distance=2, tolerance=0), dict(a=1, b=2, distance=1, tolerance=0)]
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        report = self.check(samples=5, pairs=pairs, loop_tolerance=0)
        self.assertTrue(report["ok"], report["issues"])
        self.assertEqual((report["start"], report["end"], report["samples"]), (0, 1, 5))
        self.assertLess(report["loop_error"], 1e-12)
        self.assertAlmostEqual(report["max_step"], 3 * math.sqrt(2))
        self.assertAlmostEqual(report["points"][1]["max_step"], 2 * math.sqrt(2))
        self.assertEqual(report["points"][3]["max_step"], 0)
        self.assertEqual(len(report["pairs"]), 2)
        for expected, pair in zip((2, 1), report["pairs"], strict=True):
            self.assertTrue(pair["ok"])
            self.assertAlmostEqual(pair["min"], expected)
            self.assertAlmostEqual(pair["max"], expected)
        self.assertEqual(self.check()["samples"], 33)
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_pair_break(self):
        report = self.check(times=[0, 0.25, 0.5, 0.9, 1], pairs=[dict(a=2, b=3)])
        self.assertFalse(report["ok"])
        self.assertEqual(report["issue_count"], 1)
        pair = report["pairs"][0]
        self.assertEqual((pair["min"], pair["max"], pair["max_error"], pair["worst_time"]), (0, 6, 6, 0.5))
        self.assertEqual(pair["tolerance"], 0.001)
        self.assertEqual((report["issues"][0]["type"], report["issues"][0]["pair"]), ("distance", 0))
        self.assertTrue(self.check(samples=5, pairs=[dict(a=2, b=3, tolerance=6)])["ok"])

    def test_step_and_loop(self):
        self.clip["bones"] = {"tip": dict(position={
            "0": dict(vector=[0, 0, 0], lerp_mode="step"), "0.61": [0, 2, 0]
        })}
        self.save_scene()
        times = [0.2, 0.6, 0.61, 0.8]
        report = self.check(times=times, max_step=1.5, loop_tolerance=0.1, limit=2)
        self.assertEqual((report["max_step"], report["loop_error"]), (2, 2))
        self.assertEqual((report["issue_count"], report["truncated"]), (4, True))
        step, loop = report["issues"]
        self.assertEqual((step["type"], step["point"], step["start"], step["time"]), ("step", 1, 0.6, 0.61))
        self.assertEqual((loop["type"], loop["start"], loop["time"]), ("loop", 0.2, 0.8))
        self.assertTrue(self.check(times=times)["ok"])
        self.assertTrue(self.check(times=times, max_step=2, loop_tolerance=2)["ok"])

    def test_rotated_cube_offset(self):
        self.cube["rotation"] = [0, 0, 90]
        self.clip = dict(bones={"root": dict(position=[1, 2, -1], scale=[2, 3, 4])})
        self.save_scene()
        with self.assertRaises(RuntimeError):
            self.check()
        report = self.check(times=[0, 0.8], points=[
            dict(bone="tip"),
            dict(bone="tip", cube=0),
            dict(bone="tip", cube=0, offset=[0.5, 0, 0.5]),
            dict(position=[3, 5, 1])
        ], pairs=[dict(a=0, b=1, tolerance=0), dict(a=2, b=3, tolerance=0)])
        self.assertTrue(report["ok"], report["issues"])
        self.assertEqual(report["points"][0]["first"], [3, 2, -1])
        self.assertLess(math.dist(report["points"][2]["first"], [3, 5, 1]), 1e-12)

    def test_project_track(self):
        key = dict(channel="position", interpolation="linear")
        frames = [dict(key, time=t, data_points=[dict(x=str(x), y="0", z="0")]) for t, x in [(0, 1), (2, 4)]]
        model = dict(meta=dict(model_format="free"),
                     elements=[{"type": "cube", "uuid": "box", "from": [0] * 3, "to": [2] * 3}],
                     outliner=[dict(uuid="id", name="group", children=["box"])],
                     animations=[dict(name="slide", length=2, animators={"id": dict(type="bone", keyframes=frames)})])
        (self.root / "slide.bbmodel").write_text(json.dumps(model))
        report = self.bb.call("motion_check", source="slide.bbmodel", animation="slide", samples=3,
                              points=[dict(bone="group", cube=0)], loop_tolerance=0.01)
        self.assertEqual(report["points"][0]["first"], [2, 1, 1])
        self.assertEqual(report["points"][0]["last"], [5, 1, 1])
        self.assertEqual((report["max_step"], report["loop_error"]), (1.5, 3))
        self.assertEqual([x["type"] for x in report["issues"]], ["loop"])

    def test_invalid_args(self):
        with self.assertRaises(RuntimeError):
            self.bb.call("motion_check", source=self.args["source"], points=self.points, times=[0, 1])
        for args in [dict(times=[0, 1], samples=3), dict(samples=1), dict(samples=961),
                     dict(times=[0]), dict(times=[0, 0.5, 0.5]), dict(times=[1, 0]),
                     dict(times=[-1, 0]), dict(times=[0, 1.1]), dict(times=[0, "0.4"]),
                     dict(times=[0] * 961), dict(loop_tolerance=-1), dict(max_step=-1),
                     dict(limit=0), dict(limit=101), dict(animation="unknown"),
                     dict(points=[]), dict(points=self.points * 65), dict(pairs=[dict(a=0, b=1)] * 513)]:
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.check(**args)
        for point in [dict(position=[1, 2]), dict(position=[1, 2, 3], bone="tip"),
                      dict(position=[2e9, 0, 0]), dict(bone="unknown"), dict(bone="tip", cube=1),
                      dict(bone="root", offset=[0, 0, 0]), dict(bone="tip", cube=-1),
                      dict(bone="tip", cube=0, offset=[0, 0.6, 0]), dict(bone="tip", extra=True), 5]:
            with self.subTest(point=point), self.assertRaises(RuntimeError):
                self.check(points=[point])
        for pair in [dict(a=0), dict(a=0, b=4), dict(a=-1, b=1), dict(a=0, b=1, distance=-1),
                     dict(a=0, b=1, tolerance=-1), dict(a=0, b=1, bad=0), None]:
            with self.subTest(pair=pair), self.assertRaises(RuntimeError):
                self.check(pairs=[pair])

    def test_work_limits(self):
        report = self.check(points=[dict(bone="root")] * 256, pairs=[dict(a=0, b=255)] * 512, samples=2)
        self.assertTrue(report["ok"])
        self.assertEqual((len(report["points"]), len(report["pairs"])), (256, 512))
        self.assertEqual(self.check(samples=960)["samples"], 960)
        self.bones.extend(dict(name=f"extra_{i}") for i in range(4200))
        self.save_scene()
        with self.assertRaisesRegex(RuntimeError, "Too many bone samples"):
            self.check(samples=960)
