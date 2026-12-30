import base64
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class MeshTimelineTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertIn("mesh_render", self.bb.call("status")["offline"])
        self.bb.call("texture", width=8, height=8, background="b14e3880", out="base.png")
        self.bb.call("texture", width=8, height=8, background="dd331540", out="glow.png")
        sides = {s: dict(texture=0, uv=[0, 0, 8, 8]) for s in ("up", "down", "north", "south", "west", "east")}
        block = {"name": "block", "uuid": "b", "type": "cube", "from": [-1, -1, -1], "to": [1, 1, 1],
                 "origin": [0, 0, 0], "box_uv": False, "faces": sides}
        keys = [dict(channel="position", time=t, interpolation="linear", data_points=[dict(x=x, y=0, z=0)])
                for t, x in [(0, -2), (1, 2)]]
        clip = dict(name="travel", length=1, animators=dict(pivot=dict(type="bone", keyframes=keys)))
        project = dict(meta=dict(model_format="free", format_version="5.0"), resolution=dict(width=8, height=8),
                       textures=[dict(uuid="map")], elements=[block], animations=[clip],
                       outliner=[dict(uuid="pivot", name="axis", children=["b"])])
        self.bb.call("model_save", model=project, out="scene.bbmodel", auto_open=False)
        self.view = dict(source="scene.bbmodel", animation="travel", texture="base.png", emission="glow.png",
                         center=[0, 0, 0], span=10, yaw=12, pitch=18, size=96, samples=2,
                         lighting="faceted", translucent=True, additive=True)

    def test_timeline_order(self):
        times = [1, .25, 0, .25, .75]
        for workers in (1, 3):
            folder = f"clip_{workers}"
            data = self.bb.call("mesh_render", **self.view, out=folder, times=times, workers=workers, preview=True)
            saved = json.loads((self.root / folder / "capture.json").read_text())
            self.assertEqual(saved, data["capture"])
            self.assertEqual(saved["settings"]["times"], times)
            self.assertEqual((saved["animation"], saved["clip_length"], saved["frames"]), ("travel", 1, 5))
            self.assertEqual(saved["blank_frames"] + saved["edge_frames"], [])
            frames = [(self.root / path).read_bytes() for path in data["frames"]]
            self.assertEqual(len(set(frames)), 4)
            self.assertEqual(frames[0], base64.b64decode(data["png_base64"]))
            for t, frame in zip(times, frames, strict=True):
                still = self.bb.call("mesh_render", **self.view, time=t)
                self.assertEqual(still["time"], t)
                self.assertEqual(still["clip_length"], 1)
                self.assertEqual(frame, base64.b64decode(still["png_base64"]))

    def test_camera_and_time(self):
        cameras = [dict(yaw=35, span=9), {}, dict(pitch=-12)]
        for label, marks in [("move", dict(times=[.25, .5, 1])), ("pose", dict(time=.5)), ("start", {})]:
            data = self.bb.call("mesh_render", **self.view, **marks, camera_path=cameras, out=label)
            for i, path in enumerate(data["frames"]):
                t = marks["times"][i] if "times" in marks else marks.get("time", 0)
                view = dict(self.view, **cameras[i], time=t)
                still = self.bb.call("mesh_render", **view)
                self.assertEqual((self.root / path).read_bytes(), base64.b64decode(still["png_base64"]))

    def test_invalid_times(self):
        for i, values in enumerate((
            dict(times=[]), dict(times=1), dict(times=[None]), dict(times=["0"]), dict(times=[-.01]),
            dict(times=[0, 1.01]), dict(times=[0], time=0), dict(times=[0, 1], camera_path=[{}]),
            dict(times=[.5], format="png"), dict(time=2), dict(time="0"), dict(time=None),
            dict(camera_path=[dict(time=.5)]), dict(times=[0], animation="missing"),
            dict(times=[0], animation=None), dict(times=[0], animation=False),
        )):
            folder = f"bad_{i}"
            with self.subTest(values=values), self.assertRaises(RuntimeError):
                self.bb.call("mesh_render", **dict(self.view, **values), out=folder)
            self.assertFalse((self.root / folder).exists())
        static = self.view.copy()
        del static["animation"]
        for marks in (dict(time=0), dict(times=[0]), dict(time=.5, camera_path=[{}])):
            with self.assertRaises(RuntimeError):
                self.bb.call("mesh_render", **static, **marks, out="bad_static")
        result = self.bb.call("mesh_render", **static, camera_path=[{}, dict(yaw=33)], out="fixed")
        self.assertNotIn("animation", result["capture"])
        self.assertEqual(len(result["frames"]), 2)

