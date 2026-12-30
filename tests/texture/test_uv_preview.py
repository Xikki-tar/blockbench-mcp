import base64
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    Image = None

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class UvPreviewTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertIn("uv_preview", self.bb.call("status")["offline"])
        self.args = dict(source="mount.geo.json", texture="atlas.png", bone="saddle", size=64)
        stamp = dict(op="stamp", x=0, y=0, rows=["rgrgbb..", "bybybb..", "rrggbbrg", "rrggbbby", ".lhr...."],
                     palette=dict(r="ff0000", g="00ff00", b="0000ff", y="ffff00", l="ff00007f", h="ff000080"))
        self.bb.call("texture", width=8, height=8, operations=[stamp], out="atlas.png", preview=False)
        self.cube = dict(origin=[-1, -1, -1], size=[2, 2, 2], uv=[0, 0])

    def save_scene(self, cubes, *others):
        model = dict(description=dict(texture_width=8, texture_height=8),
                     bones=[dict(name="saddle", cubes=cubes), *others])
        (self.root / self.args["source"]).write_text(json.dumps({"minecraft:geometry": [model]}))

    def render(self, **options):
        if Image is None:
            self.skipTest("Inspecting preview pixels requires Pillow")
        args = dict(self.args, center=[0, 0, 0], span=4, background="000000", preview=True)
        result = self.bb.call("uv_preview", **{**args, **options})
        with Image.open(io.BytesIO(base64.b64decode(result["png_base64"]))) as png:
            self.assertEqual(png.size, (64, 64))
            return png.convert("RGB")

    def samples(self, image, points=((24, 24), (40, 24), (24, 40), (40, 40))):
        codes = {(1, 0, 0): "r", (0, 1, 0): "g", (0, 0, 1): "b", (1, 1, 0): "y", (0, 0, 0): "."}
        return "".join(codes[tuple(int(c > 0) for c in image.getpixel(point))] for point in points)

    def test_output(self):
        self.save_scene([self.cube])
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        result = self.bb.call("uv_preview", **self.args, out="mount.png", preview=False)
        self.assertEqual((result["bone"], result["cubes"], result["size"]), ("saddle", 1, 64))
        self.assertEqual(result["center"], [0, 0, 0])
        self.assertGreaterEqual(result["span"], 2)
        self.assertEqual(result["file"], "mount.png")
        self.assertNotIn("png_base64", result)
        image = self.root / "mount.png"
        original = image.read_bytes()
        preview = self.bb.call("uv_preview", **self.args, preview=True)
        self.assertEqual(original, base64.b64decode(preview["png_base64"]))
        with self.assertRaises(RuntimeError):
            self.bb.call("uv_preview", **self.args, out="mount.png", yaw=90)
        self.assertEqual(original, image.read_bytes())
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir() if p != image})

    def test_face_views(self):
        faces = dict(south={"uv": [0, 0]}, north={"uv": [2, 2]}, east={"uv": [0, 2]}, west={"uv": [4, 2]},
                     up={"uv": [0, 0]}, down={"uv": [2, 2], "uv_size": [-2, -2]})
        self.save_scene([dict(self.cube, uv=faces)])
        for yaw, pitch, expected in ((0, 0, "rgby"), (180, 0, "gggg"), (90, 0, "rrrr"),
                                     (-90, 0, "bbbb"), (0, 90, "ybgr"), (0, -90, "rgby")):
            with self.subTest(yaw=yaw, pitch=pitch):
                image = self.render(yaw=yaw, pitch=pitch, background="142337")
                self.assertEqual(image.getpixel((3, 3)), (20, 35, 55))
                self.assertEqual(self.samples(image), expected)

    def test_uv_rotation(self):
        for turn, expected in ((0, "rgby"), (90, "bryg"), (180, "ybgr"), (270, "gyrb")):
            with self.subTest(turn=turn):
                face = dict(uv=[0, 0], uv_size=[2, 2], uv_rotation=turn)
                self.save_scene([dict(self.cube, uv={"south": face})])
                self.assertEqual(self.samples(self.render()), expected)

    def test_box_uv(self):
        for mirror, front, side in ((False, "rgby", "rrrr"), (True, "gryb", "bbbb")):
            with self.subTest(mirror=mirror):
                self.save_scene([dict(self.cube, mirror=mirror)])
                self.assertEqual(self.samples(self.render()), front)
                self.assertEqual(self.samples(self.render(yaw=90)), side)

    def test_cube_rotation(self):
        arm = dict(origin=[-5, -0.5, -0.5], size=[2, 1, 1], pivot=[-3, 0, 0], rotation=[0, 0, 90],
                   uv={"south": {"uv": [0, 2], "uv_size": [2, 2]}})
        self.save_scene([arm])
        image = self.render(center=[3, 0, 0], span=8)
        self.assertEqual(image.getbbox(), (28, 16, 36, 32))
        self.assertEqual(self.samples(image, [(32, 24), (40, 32)]), "r.")
        for rotation, color in (([0, 90, 0], "rrrr"), ([90, 0, 0], "bbbb")):
            with self.subTest(rotation=rotation):
                self.save_scene([dict(self.cube, pivot=[0, 0, 0], rotation=rotation)])
                self.assertEqual(self.samples(self.render()), color)

    def test_oblique_support(self):
        support = dict(origin=[-21.5, 51.25, 58], size=[13, 3, 12], pivot=[-15, 52.75, 64],
                       rotation=[0, 0, -25], uv={"up": {"uv": [1, 1], "uv_size": [1, 1]}})
        cap = dict(origin=[-24, 47, 56], size=[4.5, 5, 16], uv={
            "south": {"uv": [0, 2], "uv_size": [2, 2]},
            "east": {"uv": [2, 2], "uv_size": [2, 2]},
            "up": {"uv": [4, 2], "uv_size": [2, 2]},
        })
        self.save_scene([support, cap])
        image = self.render(center=[19.5, 51, 64], span=24, yaw=30, pitch=35)
        self.assertEqual(self.samples(image, [(26, 47), (42, 38), (37, 31), (23, 22)]), "rgby")

    def test_cutout_depth(self):
        back = dict(self.cube, origin=[-1, -1, -3], uv={"south": {"uv": [4, 2]}})
        front = dict(self.cube, uv={"south": {"uv": [0, 4], "uv_size": [4, 1]}})
        child = dict(name="hidden", parent="saddle", cubes=[dict(self.cube, origin=[-1, -1, 2])])
        for cubes in ([front, back], [back, front]):
            with self.subTest(first=cubes[0]["origin"]):
                self.save_scene(cubes, child)
                image = self.render()
                self.assertEqual(self.samples(image, [(20, 32), (28, 32), (36, 32), (44, 32)]), "bbrr")

    def test_invalid_options(self):
        self.save_scene([self.cube])
        args = dict(self.args, out="invalid.png")
        for options in (dict(size=63), dict(size=1537), dict(size=64.5), dict(span=0), dict(span=-2),
                        dict(span=0.0009), dict(span=131073), dict(pitch=-91), dict(pitch=91), dict(yaw="90"),
                        dict(pitch=True), dict(center=[0, 0]), dict(center=[0, "y", 0]),
                        dict(background="purple"), dict(bone="missing"), dict(out="invalid.jpg")):
            with self.subTest(options=options), self.assertRaises(RuntimeError):
                self.bb.call("uv_preview", **{**args, **options})
        self.assertEqual({p.name for p in self.root.iterdir()}, {"mount.geo.json", "atlas.png"})

    def test_invalid_geometry(self):
        for patch in (dict(size=[-1, 2, 2]), dict(uv=[1, 0]), dict(uv={"south": {"uv": [7, 0]}}),
                      dict(uv={"south": {"uv": [1, 2], "uv_size": [-2, 1]}}),
                      dict(uv={"south": {"uv": [0, 0], "uv_rotation": 45}})):
            self.save_scene([{**self.cube, **patch}])
            with self.subTest(patch=patch), self.assertRaises(RuntimeError):
                self.bb.call("uv_preview", **self.args, out="invalid.png")
        self.save_scene([self.cube], dict(name="saddle", cubes=[self.cube]))
        with self.assertRaises(RuntimeError):
            self.bb.call("uv_preview", **self.args, out="invalid.png")
        self.assertFalse((self.root / "invalid.png").exists())
