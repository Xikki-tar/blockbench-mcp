import base64
import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


def cube(origin, size=(1, 1, 1), **options):
    return dict(origin=origin, size=size, **options)


class CollisionTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)

    def geometry(self, *bones):
        model = {"minecraft:geometry": [{"bones": bones}]}
        (self.root / "model.geo.json").write_text(json.dumps(model))

    def check(self, source="model.geo.json", **args):
        return self.bb.call("collision_check", source=source, **args)

    def test_shape_grid(self):
        self.assertIn("collision_shape", self.bb.call("status")["offline"])
        self.geometry(dict(name="rotor", rotation=[0, 0, 90], cubes=[cube([-2, 0, 0], [2, 1, 1])]),
                      dict(name="light", cubes=[cube([-1, 0, 0])]))
        options = dict(source="model.geo.json", size=[3, 2, 2], origin=[-1, 0, 0], density=1)
        result = self.bb.call("collision_shape", bones=["rotor"], **options)
        self.assertEqual(result["size"], [3, 2, 2])
        self.assertEqual(result["filled"], 2)
        self.assertEqual(base64.b64decode(result["bits"]), bytes([9, 0]))
        rod = {"from": [1.5, 0.5, 1.5], "to": [1.5, 1.5, 1.5], "radius": 0.4}
        both = self.bb.call("collision_shape", capsules=[rod], **options)
        self.assertEqual(base64.b64decode(both["bits"]), bytes([11, 9]))

    def test_shape_shell(self):
        shell = {"from": [1.5, 1.5, 1.5], "radius": 1.1, "inner": 0.9}
        result = self.bb.call("collision_shape", capsules=[shell], size=[3]*3, density=1)
        self.assertEqual(result["filled"], 6)
        bits = int.from_bytes(base64.b64decode(result["bits"]), "little")
        self.assertEqual(bits, sum(1 << i for i in (4, 10, 12, 14, 16, 22)))
        for options in ({}, dict(capsules=[]), dict(capsules=[shell], size=[64]*3, density=4),
                        dict(capsules=[dict(shell, inner=1.1)]), dict(capsules=[shell], time=0),
                        dict(capsules=[shell], density=0), dict(capsules=[shell], size=[3, 3])):
            with self.subTest(options=options), self.assertRaises(RuntimeError):
                self.bb.call("collision_shape", **options)

    def test_shape_panes(self):
        self.geometry(dict(name="glass", cubes=[cube([-1, 0, 0], [0, 2, 2])]))
        options = dict(source="model.geo.json", size=[2, 2, 2])
        empty = self.bb.call("collision_shape", **options)
        self.assertEqual(empty["filled"], 0)
        glass = self.bb.call("collision_shape", **options, sheet_thickness=1)
        self.assertEqual(base64.b64decode(glass["bits"]), b"\x66" * 8)

    def test_adjacent(self):
        self.geometry(dict(name="frame", rotation=[17, 26, 30], cubes=[
            cube([0, 0, 0]), cube([1, 0, 0]), cube([1, 1, 0]), cube([1, 1, 1])
        ]))
        result = self.check(tolerance=0)
        self.assertEqual(result["candidates"], 6)
        self.assertTrue(result["ok"], result["issues"])

    def test_intersection_limit(self):
        self.geometry(dict(name="panel", cubes=[
            cube([1, 2, 3], name="outer"), cube([1, 2, 3], name="inner")
        ]))
        result = self.check(limit=2)
        self.assertFalse(result["ok"])
        self.assertTrue(result["truncated"])
        self.assertEqual((result["intersections"], result["z_fighting"], result["issue_count"]), (1, 6, 7))
        self.assertEqual(len(result["issues"]), 2)
        first = result["issues"][0]
        self.assertEqual(first["depth"], 1)
        self.assertEqual(first["a"], dict(bone="panel", index=0, name="outer"))
        self.assertEqual(first["b"], dict(bone="panel", index=1, name="inner"))
        self.assertEqual(self.check(limit=7)["issues"][:2], result["issues"])

    def test_remote_joint(self):
        self.geometry(
            dict(name="root"),
            dict(name="rail", parent="root", rotation=[17, 26, 30],
                 cubes=[cube([i, 0, 0]) for i in range(40)])
        )
        clip = dict(bones={"root": dict(scale=1000), "rail": dict(position=[900000] * 3, scale=0.001)})
        (self.root / "far.json").write_text(json.dumps(dict(animations={"far": clip})))
        result = self.check(animations="far.json", tolerance=0)
        self.assertTrue(result["ok"], result["issues"])

    def test_thresholds(self):
        self.geometry(dict(name="frame", cubes=[cube([0, 0, 0]), cube([0.999995, 0.1, 0.2])]))
        self.assertTrue(self.check()["ok"])
        self.assertAlmostEqual(self.check(tolerance=0)["issues"][0]["depth"], 0.000005)
        self.geometry(dict(name="frame", cubes=[cube([0, 0, 0]), cube([1.03, 1.04, 0])]))
        self.assertTrue(self.check(gap=0.04)["ok"])
        result = self.check()
        self.assertEqual(result["gaps"], 1)
        self.assertAlmostEqual(result["issues"][0]["distance"], 0.05)
        self.geometry(dict(name="frame", cubes=[cube([0, 0, 0], [4, 4, 1]), cube([1, 1, 1.02])]))
        self.assertAlmostEqual(self.check()["issues"][0]["distance"], 0.02)
        self.assertTrue(self.check(gap=0)["ok"])

    def test_visible_sheets(self):
        front = {"north": {"uv": [0, 0]}}
        back = {"south": {"uv": [1, 0]}}
        self.geometry(dict(name="flat", rotation=[17, 43, 26], cubes=[
            cube([0, 0, 0], [2, 2, 0], uv=front),
            cube([0.5, 0.5, 0.0007], [1, 1, 0], uv=front),
            cube([0, 0, 0], [2, 2, 0], uv=back),
            cube([2, 0, 0], [1, 2, 0], uv=front),
            cube([0, 0, 0], [2, 2, 0], uv={}),
            cube([0, 0, 0], [2, 0, 0], uv=front),
        ]))
        result = self.check(gap=0)
        self.assertEqual(result["issue_count"], 1, result["issues"])
        issue = result["issues"][0]
        self.assertEqual(issue["type"], "z_fighting")
        self.assertEqual((issue["a"]["face"], issue["b"]["face"]), ("north", "north"))
        self.assertAlmostEqual(issue["distance"], 0.0007)
        self.assertTrue(self.check(gap=0, coplanar=0.0005)["ok"])

    def test_skew_edges(self):
        self.geometry(dict(name="rods", rotation=[0, 25, 0], cubes=[
            cube([-3, -0.5, -0.5], [6, 1, 1], rotation=[45, 0, 0]),
            cube([-3, -0.5, 1], [6, 1, 1], rotation=[45, 0, 90], pivot=[0, 0, 1.5])
        ]))
        result = self.check()
        self.assertEqual(result["candidates"], 1)
        self.assertTrue(result["ok"], result["issues"])
        self.assertAlmostEqual(self.check(gap=0.1)["issues"][0]["distance"], 1.5 - math.sqrt(2))

    def test_scaled_animation(self):
        self.geometry(
            dict(name="root", rotation=[35, 0, 15]),
            dict(name="rail", parent="root", rotation=[0, 0, 45]),
            dict(name="fixed", parent="rail", cubes=[cube([0, 0, 0], [4, 0.5, 1], uv={})]),
            dict(name="slider", parent="rail", cubes=[cube([0, 0.75, 0], [4, 0.5, 1], uv={})]),
            dict(name="unused", cubes=[cube([0, 0, 0])]),
        )
        clip = dict(animation_length=1, bones={
            "root": dict(scale=[2, 0.5, 1.3]),
            "slider": dict(position={"0": [0, 0, 0], "1": [0, -0.5, 0]})
        })
        (self.root / "track.json").write_text(json.dumps(dict(animations={"move": clip})))
        args = dict(animations="track.json", animation="move", bones=["fixed", "slider"], gap=0.2)
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        result = self.check(**args, times=[1, 0, 0.5, 1])
        self.assertEqual((result["samples"], result["cubes"]), (4, 2))
        self.assertEqual([x["time"] for x in result["issues"]], [1, 0, 1])
        self.assertEqual([x["type"] for x in result["issues"]], ["intersection", "gap", "intersection"])
        physical = 0.25 / math.sqrt(0.5 / 4 + 0.5 / 0.25)
        self.assertAlmostEqual(result["issues"][0]["depth"], physical)
        self.assertAlmostEqual(result["issues"][1]["distance"], physical)
        self.assertTrue(self.check(**args, time=0.5)["ok"])
        with self.assertRaises(RuntimeError):
            self.check(**args, times=[0, 1.1])
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_reflection(self):
        self.geometry(
            dict(name="front", cubes=[cube([0, 0, 0], uv={"south": {"uv": [0, 0]}})]),
            dict(name="back", cubes=[cube([0, 0, -1], uv={"north": {"uv": [0, 0]}})]),
        )
        clip = dict(bones={"back": dict(scale=[1, 1, -1])})
        (self.root / "flip.json").write_text(json.dumps(dict(animations={"flip": clip})))
        self.assertTrue(self.check()["ok"])
        result = self.check(animations="flip.json")
        self.assertEqual((result["intersections"], result["z_fighting"]), (1, 1))
        issue = result["issues"][1]
        self.assertEqual((issue["a"]["face"], issue["b"]["face"]), ("south", "north"))

    def test_java_containment(self):
        model = {"elements": [
            {"from": [-2, -2, -2], "to": [2, 2, 2]},
            {"from": [-0.5] * 3, "to": [0.5] * 3,
             "rotation": dict(origin=[0, 0, 0], axis="z", angle=45)}
        ]}
        (self.root / "block.json").write_text(json.dumps(model))
        result = self.check("block.json", bones=["root"])
        self.assertEqual(result["issue_count"], 1)
        self.assertAlmostEqual(result["issues"][0]["depth"], 2.5)

    def test_project_visibility(self):
        item = {"type": "cube", "from": [0, 0, 0], "to": [1, 1, 1]}
        model = dict(meta=dict(model_format="free"), outliner=["one", "hidden", "two"], elements=[
            dict(item, uuid="one"), dict(item, uuid="hidden", visibility=False),
            dict(item, uuid="two", faces={"north": {"texture": None}})
        ])
        (self.root / "scene.bbmodel").write_text(json.dumps(model))
        result = self.check("scene.bbmodel")
        self.assertEqual((result["cubes"], result["intersections"], result["z_fighting"]), (2, 1, 0))
        self.assertEqual(result["issues"][0]["b"]["index"], 2)

    def test_sparse_and_invalid(self):
        self.geometry(dict(name="rail", cubes=[cube([0, 2 * i, 0]) for i in range(2100)]))
        result = self.check()
        self.assertTrue(result["ok"])
        self.assertEqual(result["candidates"], 0)
        with self.assertRaisesRegex(RuntimeError, "Too many cube samples"):
            self.check(times=[0] * 960)
        self.geometry(dict(name="rail", cubes=[cube([0, 0, 0])]))
        for args in [dict(limit=0), dict(limit=101), dict(tolerance=-1), dict(tolerance=1.1),
                     dict(gap=-1), dict(gap=17), dict(coplanar=-1), dict(coplanar=2),
                     dict(time=0, times=[0]), dict(time=1), dict(times=["0"]), dict(times=[]),
                     dict(times=[0] * 961), dict(time=-1), dict(time=1001), dict(bones=[]),
                     dict(bones=["rail", "rail"]), dict(bones=["none"]), dict(bones=[False]),
                     dict(bones=["rail"] * 257), dict(source="../file.geo.json")]:
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.check(**args)
