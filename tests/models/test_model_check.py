import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class ModelCheckTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.path = "model.geo.json"

    def save_geometry(self, bones, **options):
        desc = {"texture_width": 16, "texture_height": 8, **options}
        model = {"minecraft:geometry": [{"description": desc, "bones": bones}]}
        self.bb.call("model_save", model=model, out=self.path)

    def test_hd_pair(self):
        self.save_geometry([
            {"name": "child", "parent": "root", "cubes": [
                {"origin": [1, 0, 0], "size": [2, 2, 0], "uv": {"north": {"uv": [16, 8], "uv_size": [-2, -2]}}},
                {"origin": [0, 0, 0], "size": [1, 1, 1], "uv": [1, 2]},
            ]},
            {"name": "root"},
            {"name": "sibling"},
        ])
        for path in ("base.png", "light.png"):
            self.bb.call("texture", width=64, height=32, out=path, preview=False)
        clips = {"animations": {"start": {"loop": False, "bones": {"child": {"scale": 1}}}}}
        self.bb.call("model_save", model=clips, out="start.animation.json")
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        result = self.bb.call("model_check", source=self.path, animations="start.animation.json",
                              texture="base.png", emission="light.png")
        self.assertTrue(result["ok"], result["issues"])
        self.assertEqual((result["bones"], result["cubes"], result["animations"]), (3, 2, 1))
        self.assertEqual(result["resolution"], [16, 8])
        self.assertEqual(result["texture_size"], [64, 32])
        self.assertEqual(result["uv"]["faces"], 7)
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_parent_cycles(self):
        bones = [{"name": f"part_{i}", "parent": f"part_{(i+1) % 6000}"} for i in range(6000)]
        bones.extend([{"name": "self", "parent": "self"}, {"name": "tail", "parent": "part_40"}])
        self.save_geometry(bones)
        result = self.bb.call("model_check", source=self.path)
        self.assertFalse(result["ok"])
        self.assertEqual([item["type"] for item in result["issues"]], ["parent_cycle", "parent_cycle"])

    def test_broken_links(self):
        self.save_geometry([{"name": "a", "parent": "lost"}, {"name": "a"}, {"name": "__proto__"}])
        clips = {"animations": {"open": {"bones": {"unknown": {}}}, "close": {"bones": {"a": {}}}}}
        self.bb.call("model_save", model=clips, out="actions.animation.json")
        result = self.bb.call("model_check", source=self.path, animations="actions.animation.json")
        self.assertCountEqual([issue["type"] for issue in result["issues"]],
                              ["duplicate_bone", "invalid_bone_name", "missing_parent", "missing_bone"])
        self.assertEqual(result["animations"], 2)
        sample = self.bb.call("model_check", source=self.path, animations="actions.animation.json", limit=1)
        self.assertEqual(sample["issue_count"], 4)
        self.assertTrue(sample["truncated"])
        self.assertEqual(len(sample["issues"]), 1)

    def test_cube_vectors(self):
        self.save_geometry([{"name": "body", "pivot": [0, 0], "cubes": [
            {"origin": ["x", 0, 0], "size": [1, -2, 3]},
            {"rotation": [0, 0, 0, 0], "size": [0, 0, 1]},
        ]}], texture_height=0)
        result = self.bb.call("model_check", source=self.path)
        self.assertCountEqual([issue["type"] for issue in result["issues"]],
                              ["invalid_vector"] * 3 + ["invalid_size"] * 2 + ["invalid_resolution"])

    def test_texture_bounds(self):
        self.save_geometry([{"name": "panel", "cubes": [
            {"size": [1, 1, 1]},
            {"size": [2, 2, 2], "uv": {"up": {"uv": [15, 7], "uv_size": [2, 2]}}},
        ]}])
        self.bb.call("texture", width=32, height=32, out="square.png", preview=False)
        self.bb.call("texture", width=16, height=8, out="light.png", preview=False)
        result = self.bb.call("model_check", source=self.path, texture="square.png", emission="light.png")
        self.assertCountEqual([issue["type"] for issue in result["issues"]],
                              ["texture_aspect", "emission_size", "uv_out_of_bounds"])
        self.assertEqual(result["uv"]["out_of_bounds"], 1)
        self.assertTrue(any("cubes/1/uv/up" in issue["path"] for issue in result["issues"]))
        result = self.bb.call("model_check", source=self.path, emission="light.png")
        self.assertIn("emission_without_texture", [issue["type"] for issue in result["issues"]])

    def test_geometry_count(self):
        self.bb.call("model_save", model={"minecraft:geometry": [{}, {}]}, out=self.path)
        result = self.bb.call("model_check", source=self.path)
        self.assertEqual(result["issues"][0]["type"], "geometry_count")
        for limit in (0, 101):
            with self.subTest(limit=limit), self.assertRaises(RuntimeError):
                self.bb.call("model_check", source=self.path, limit=limit)

    def test_face_limit(self):
        self.save_geometry([{"name": "root", "cubes": [{"size": [1, 1, 1], "uv": [30, 30]}]}])
        result = self.bb.call("model_check", source=self.path, limit=2)
        self.assertEqual(result["issue_count"], 6)
        self.assertTrue(result["truncated"])
        self.assertEqual(len(result["issues"]), 2)
