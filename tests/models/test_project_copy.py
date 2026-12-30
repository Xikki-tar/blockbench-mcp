import base64
import copy
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import ROOT, Blockbench


class ProjectCopyTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.args = dict(source="source.bbmodel", out="folder/view.bbmodel", scale=0.135)
        self.cube = {"type": "cube", "uuid": "cube_a", "from": [-1.185625, 74.814375, -1.185625],
                     "to": [1.185625, 77.185625, 1.185625], "inflate": 0.125,
                     "origin": [0, 76, 0], "rotation": [0, 0, 45],
                     "faces": {"south": {"uv": [0.25, 1, 2, 0], "texture": 0}}}
        self.motion = {"channel": "position", "uuid": "key_a", "time": 0.75,
                       "data_points": [{"x": "0", "y": "-0.0000034", "z": "3.375"},
                                       {"x": 1, "y": -3.25, "z": 0.1}],
                       "bezier_left_value": [0, 0, 1], "bezier_right_value": [1, 0, 0],
                       "bezier_left_time": [1, 0, 0]}
        self.frames = [self.motion, {"channel": "rotation", "data_points": [{"x": "q.time", "y": 2, "z": 3}]},
                       {"channel": "scale", "data_points": [{"x": 1, "y": 2, "z": 3}]}]
        self.model = {"meta": {"model_format": "geckolib_model", "format_version": "5.0"},
                      "name": "sample", "visible_box": [16, 8, 4.75], "elements": [self.cube],
                      "groups": [{"uuid": "a", "name": "beam", "origin": [0, 76, 0], "children": []}],
                      "outliner": [{"uuid": "a", "children": ["cube_a"]}],
                      "animations": [{"animators": {"a": {"keyframes": self.frames}, "b": {"name": "filler"}}}]}

    def save_source(self):
        content = json.dumps(self.model).encode()
        (self.root / self.args["source"]).write_bytes(content)
        return content

    def test_scale_project(self):
        source = self.save_source()
        report = self.bb.call("project_copy", **self.args, visible_box=[3, 2, 0.5], name="sample_view")
        self.assertEqual((report["cubes"], report["groups"], report["animations"], report["position_keys"]),
                         (1, 1, 1, 1))
        self.assertEqual((report["format"], report["file"], report["texture_replaced"]),
                         ("bbmodel", self.args["out"], False))
        model = self.bb.call("model_read", source=report["file"])["model"]
        expected = copy.deepcopy(self.model)
        expected["visible_box"] = [3, 2, 0.5]
        expected["name"] = "sample_view"
        for node in expected["elements"] + expected["groups"]:
            for key in ("from", "to", "origin"):
                if key in node:
                    node[key] = [round(v * 0.135, 7) for v in node[key]]
        expected["elements"][0]["inflate"] = round(self.cube["inflate"] * 0.135, 7)
        frame = expected["animations"][0]["animators"]["a"]["keyframes"][0]
        frame["data_points"] = [{"x": "0.0", "y": "-4.6e-07", "z": "0.455625"},
                                {"x": 0.135, "y": -0.43875, "z": 0.0135}]
        frame["bezier_left_value"] = [0, 0, 0.135]
        frame["bezier_right_value"] = [0.135, 0, 0]
        self.assertEqual(model, expected)
        self.assertEqual((self.root / self.args["source"]).read_bytes(), source)
        with self.assertRaises(RuntimeError):
            self.bb.call("project_copy", **self.args)
        self.assertEqual(self.bb.call("model_read", source=report["file"])["model"], expected)

    def test_legacy_outliner(self):
        self.model.pop("groups")
        self.model.pop("animations")
        self.cube.pop("type")
        branch = self.model["outliner"][0]
        branch.update(origin=[1, 2, 3], children=[{"origin": [0, 1, 0], "children": ["cube_a"]}])
        self.save_source()
        report = self.bb.call("project_copy", **{**self.args, "scale": 2})
        model = self.bb.call("model_read", source=report["file"])["model"]
        self.assertEqual(report["groups"], 2)
        self.assertEqual(model["outliner"][0]["origin"], [2, 4, 6])
        self.assertEqual(model["outliner"][0]["children"][0]["origin"], [0, 2, 0])
        self.assertEqual(model["visible_box"], self.model["visible_box"])

    def test_atlas_bytes(self):
        original = self.bb.call("texture", width=2, height=2, background="010203ff")
        atlas = {"width": 2, "height": 2, "uuid": "atlas_a", "internal": True,
                 "source": "data:image/png;base64," + original["png_base64"]}
        self.model["textures"] = [atlas]
        self.save_source()
        self.bb.call("texture", width=2, height=2, background="6e22e819", out="new.png", preview=False)
        self.bb.call("texture", width=1, height=1, background="abcdef00", out="bad.png", preview=False)
        with self.assertRaises(RuntimeError):
            self.bb.call("project_copy", **self.args, texture="bad.png")
        for textures in ([], [atlas, atlas], [{**atlas, "width": 4}], [{**atlas, "layers_enabled": True}],
                         [{**atlas, "source": "external.png"}]):
            self.model["textures"] = textures
            self.save_source()
            with self.assertRaises(RuntimeError):
                self.bb.call("project_copy", **self.args, texture="new.png")
        self.model["textures"] = [atlas]
        self.save_source()
        report = self.bb.call("project_copy", source=self.args["source"], out=self.args["out"], texture="new.png")
        self.assertTrue(report["texture_replaced"])
        model = self.bb.call("model_read", source=report["file"])["model"]
        atlas["source"] = "data:image/png;base64," + base64.b64encode((self.root / "new.png").read_bytes()).decode()
        self.assertEqual(self.model, model)

    def test_reject_ambiguous(self):
        self.save_source()
        for args in ({"scale": 0}, {"scale": 129}, {"visible_box": [1, 2]}, {"visible_box": [-2, 1, -2]},
                     {"source": "../source.bbmodel"}, {"out": "../bad.bbmodel"}, {"out": "copy.json"},
                     {"name": "bad/path"}, {"name": "constructor"}):
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.bb.call("project_copy", **{**self.args, **args})
        for target, key, value in ((self.cube, "type", "mesh"), (self.cube, "box_uv", True),
                                   (self.cube, "from", [1, 2]), (self.motion, "data_points", []),
                                   (self.motion["data_points"][0], "x", "q.time * 2"),
                                   (self.motion["data_points"][0], "x", "Infinity"),
                                   (self.model, "animations", ["invalid"])):
            previous = target.get(key)
            target[key] = value
            self.save_source()
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                self.bb.call("project_copy", **self.args)
            target[key] = previous
        self.assertFalse((self.root / self.args["out"]).exists())

    def test_copper_orbit(self):
        source = ROOT / "workspace/copper_orbit/project/model.bbmodel"
        shutil.copyfile(source, self.root / self.args["source"])
        report = self.bb.call("project_copy", **self.args)
        self.assertEqual((report["cubes"], report["groups"], report["position_keys"]), (41, 3, 0))
        model = self.bb.call("model_read", source=report["file"])["model"]
        original = json.loads(source.read_text())
        self.assertEqual(model["textures"], original["textures"])
        self.assertEqual(model["animations"], original["animations"])
