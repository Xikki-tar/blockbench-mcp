import base64
import io
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    Image = None

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import ROOT, Blockbench


class OfflineTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=True)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        status = self.bb.call("status")
        self.assertFalse(status["connected"])
        self.assertTrue({"render_offline", "uv_pick"}.issubset(status["offline"]))
        self.view = dict(source="scene.geo.json", texture="atlas.png", center=[0, 0, 0], span=4,
                         size=64, background="000000")
        palette = dict(r="ff0000", g="00ff00", b="0000ff", y="ffff00", h="ff000080", j="00ff0080")
        for file, rows, colors in [
            ("atlas.png", ["rgbyhj..", "byrgrg..", "rrggbbbb", "rrggbbbb"], palette),
            ("glow.png", ["......lw"], dict(l="512ed0", w="010101")),
        ]:
            op = dict(op="stamp", x=0, y=0, rows=rows, palette=colors)
            self.bb.call("texture", width=8, height=8, operations=[op], out=file, preview=False)
        self.cube = dict(name="bar", origin=[-1, -1, -1], size=[2, 2, 2], shade=False, uv=[0, 0])
        self.save([self.cube])

    def save(self, cubes, **kwargs):
        bone = dict(name="rim", cubes=cubes)
        bone.update(kwargs)
        scene = dict(description=dict(texture_width=8, texture_height=8), bones=[bone])
        (self.root / self.view["source"]).write_text(json.dumps({"minecraft:geometry": [scene]}))

    def sheet(self, swatch, z=0):
        return dict(self.cube, name=f"panel_{swatch}", origin=[-1, -1, z], size=[2, 2, 0],
                    uv=dict(south=dict(uv=[swatch, 0], uv_size=[1, 1])))

    def clip(self, channels):
        clip = dict(animation_length=2, bones=dict(rim=channels))
        (self.root / "clip.json").write_text(json.dumps(dict(animations=dict(turn=clip))))
        self.view.update(animations="clip.json", animation="turn")

    def render(self, **args):
        return self.bb.call("render_offline", **{**self.view, **args})

    def pick(self, **args):
        return self.bb.call("uv_pick", **{**self.view, "x": 32, "y": 32, **args})

    def pixel(self, data, at=(32, 32)):
        if Image is None:
            self.skipTest("Inspecting PNG pixels requires Pillow")
        with Image.open(io.BytesIO(base64.b64decode(data["png_base64"]))) as image:
            return image.convert("RGB").getpixel(at)

    def test_project_matches_native(self):
        shutil.copytree(ROOT / "workspace/copper_orbit", self.root / "demo")
        common = dict(size=96, samples=2, time=0.5, animation="orbit", yaw=32, pitch=27)
        project = self.bb.call("render_offline", source="demo/project/model.bbmodel", **common)
        native = self.bb.call("render_offline", source="demo/native/model.geo.json", **common,
                              animations="demo/native/model.animation.json", texture="demo/native/texture.png")
        self.assertEqual(project["png_base64"], native["png_base64"])
        self.assertEqual(project["faces"], 198)
        self.assertEqual(project["camera"], native["camera"])
        self.assertGreater(project["margin"], 0)
        self.assertNotIn("auto_open", project)
        result = self.bb.call("uv_pick", **project["view"], x=48, y=48, preview=True)
        self.assertEqual(result["hit"]["bone"], "heart")
        self.assertEqual(result["hit"]["cube"], "stone")
        self.assertIn("png_base64", result)
        self.assertEqual(result["total_samples"], 4)
        self.assertEqual(result["covered_samples"], 4)
        self.assertNotIn("editor", result)

    def test_png_is_immutable(self):
        initial = self.render(out="render/first.png", distance=10, samples=3)
        self.assertEqual((self.root / initial["file"]).read_bytes(), base64.b64decode(initial["png_base64"]))
        self.assertNotIn("png_base64", self.render(out="render/second.png", preview=False))
        with self.assertRaises(RuntimeError):
            self.render(out="render/first.png", yaw=45)
        self.assertEqual((self.root / initial["file"]).read_bytes(), base64.b64decode(initial["png_base64"]))
        self.assertIsNone(self.pick(x=0, y=0)["hit"])
        self.assertEqual(self.pick(x=0, y=0)["layers"], [])

    def test_geo_faces_and_quarter_turns(self):
        for turn, codes in [(0, "rgby"), (90, "bryg"), (180, "ybgr"), (270, "gyrb")]:
            face = dict(uv=[0, 0], uv_size=[2, 2], uv_rotation=turn)
            self.save([dict(self.cube, uv=dict(south=face))])
            scene = self.render()
            colors = dict(r=(255, 0, 0), g=(0, 255, 0), b=(0, 0, 255), y=(255, 255, 0))
            for (x, y), code in zip(((24, 24), (40, 24), (24, 40), (40, 40)), codes):
                self.assertEqual(self.pixel(scene, (x, y)), colors[code])
                hit = self.pick(x=x, y=y)["hit"]
                self.assertEqual(hit["face"], "south")
                self.assertEqual(tuple(hit["rgba"][:3]), colors[code])
        self.save([self.cube])
        for angle, face in [((0, 0), "south"), ((-90, 0), "west"), ((90, 0), "east"),
                            ((180, 0), "north"), ((0, 90), "up"), ((0, -90), "down")]:
            hit = self.pick(yaw=angle[0], pitch=angle[1])["hit"]
            self.assertEqual(hit["face"], face)
            self.assertEqual(hit["path"], f"/minecraft:geometry/0/bones/0/cubes/0/uv/{face}")

    def test_opposite_angle_notation(self):
        face = dict(uv=[0, 0], uv_size=[2, 1])
        self.save([dict(self.cube, uv=dict(north=face, west=face))])
        for yaw in (180, 270):
            view = dict(size=65, yaw=yaw)
            other = dict(size=65, yaw=yaw - 360)
            self.assertEqual(self.render(**view)["png_base64"], self.render(**other)["png_base64"])
            for camera in (view, other):
                self.assertEqual(self.pick(**camera)["hit"]["texel"], [1, 0])
                self.assertEqual(self.pixel(self.render(**camera)), (0, 255, 0))

    def test_mirrored_plane(self):
        self.save([self.sheet(0)])
        self.clip(dict(scale=[-1, 1, 1]))
        self.assertEqual(self.pick()["hit"]["face"], "south")
        self.assertEqual(self.pixel(self.render()), (255, 0, 0))
        self.assertIsNone(self.pick(yaw=180)["hit"])

    def test_project_box_uv(self):
        sides = ("west", "east", "up", "down", "north", "south")
        faces = {k: {"texture": 0} for k in sides}
        cube = {"from": [-1, -1, -1], "to": [1, 1, 1], "faces": faces, "uuid": "bar", "type": "cube"}
        project = dict(meta=dict(model_format="bedrock", box_uv=True), elements=[cube], outliner=["bar"],
                       resolution=dict(width=16, height=16))
        self.bb.call("texture", width=16, height=16, background="b1d0fe", out="large.png", preview=False)
        path = self.root / "box.bbmodel"
        for offset, mirrored in ((0, False), (4, True)):
            cube.update(uv_offset=[offset, offset], mirror_uv=mirrored)
            path.write_text(json.dumps(project))
            result = self.pick(source=path.name, texture="large.png")["hit"]
            self.assertEqual(result["texel"], [7 if not mirrored else 10, 3 + offset])
            self.assertTrue(result["box_uv"])
            self.assertEqual(result["uv_source"], "/elements/0/uv_offset")
            hit = self.pick(source=path.name, texture="large.png", yaw=90)["hit"]
            self.assertEqual(hit["texel"], [1 if not mirrored else 8, 3 + offset])
        cube["faces"]["south"]["texture"] = None
        path.write_text(json.dumps(project))
        self.assertIsNone(self.pick(source=path.name, texture="large.png")["hit"])

    def test_nested_clip_projection(self):
        self.save([self.sheet(0, 0), self.sheet(1, 2)])
        self.assertEqual(self.pick(distance=1)["hit"]["index"], 0)
        self.assertEqual(self.pixel(self.render(distance=1)), (255, 0, 0))
        self.save([dict(self.sheet(2), rotation=[0, 60, 0])])
        hit = self.pick(distance=0.25, size=65)["hit"]
        self.assertAlmostEqual(hit["world"][0], 0)
        self.assertAlmostEqual(hit["world"][2], 0)
        self.assertEqual(self.pixel(self.render(distance=0.25, size=65)), (0, 0, 255))

    def test_perspective_pick(self):
        self.save([dict(self.cube, uv=dict(south=dict(uv=[0, 0], uv_size=[2, 2])))])
        view = dict(distance=5, size=65)
        result = self.pick(**view, x=42, y=22)
        point = result["hit"]["world"]
        self.assertAlmostEqual(point[2], 1)
        self.assertAlmostEqual(point[0], 10 * 4 / 65 * (1 - 1 / 5))
        self.assertAlmostEqual(point[1], point[0])
        self.assertEqual(result["hit"]["texel"], [1, 0])
        self.assertEqual(self.pixel(self.render(**view), (42, 22)), (0, 255, 0))
        hit = self.pick(**view, samples=3, sample=[2, 1])
        self.assertEqual(hit["sample"], [2, 1])
        self.assertEqual(hit["covered_samples"], 9)
        self.assertEqual(hit["hit"]["texel"], [1, 1])

    def test_depth_and_occlusion(self):
        self.save([self.sheet(4, 1), self.sheet(6, -1), self.sheet(2), self.sheet(5, 0.5)])
        result = self.pick(emission="glow.png")
        self.assertEqual([layer["index"] for layer in result["layers"]], [0, 3, 2])
        self.assertEqual([layer["kind"] for layer in result["layers"]], ["translucent"] * 2 + ["opaque"])
        self.assertEqual(self.pixel(self.render(emission="glow.png")), (128, 64, 63))
        brief = self.pick(limit=1)
        self.assertTrue(brief["truncated"])
        self.assertEqual(brief["layers_total"], 3)
        self.assertEqual(len(brief["layers"]), 1)

    def test_coplanar_layers(self):
        self.save([self.sheet(4), self.sheet(5)])
        self.assertEqual(self.pick()["hit"]["cube"], "panel_5")
        self.assertEqual(self.pixel(self.render()), (64, 128, 0))
        self.save([self.sheet(4), self.sheet(1), self.sheet(0)])
        self.assertEqual(self.pick()["hit"]["cube"], "panel_1")
        self.assertEqual(self.pixel(self.render()), (0, 255, 0))

    def test_emission_only(self):
        self.save([self.sheet(6)])
        self.assertTrue(self.render()["blank"])
        self.assertIsNone(self.pick()["hit"])
        self.assertEqual(self.pick(emission="glow.png")["hit"]["kind"], "emission")
        self.assertEqual(self.pixel(self.render(emission="glow.png")), (81, 46, 208))
        self.assertIsNone(self.pick(emission="glow.png", gain=0)["hit"])
        self.save([self.sheet(7)])
        self.assertIsNone(self.pick(emission="glow.png", gain=0.1)["hit"])
        self.assertTrue(self.render(emission="glow.png", gain=0.1)["blank"])

    def test_glass_limit(self):
        panels = [self.sheet(4, i / 100) for i in range(257)]
        for order in (panels, list(reversed(panels))):
            self.save(order)
            with self.assertRaisesRegex(RuntimeError, "overlapping glass"):
                self.render()

    def test_java_parent_rescale(self):
        path = self.root / "assets/example/models/block"
        path.mkdir(parents=True)
        elem = {"from": [-1, -1, -1], "to": [1, 1, 1], "name": "frame",
                "faces": {"south": {"uv": [0, 0, 4, 4], "texture": "#metal"}},
                "rotation": dict(origin=[0, 0, 0], axis="z", angle=45, rescale=True)}
        (path / "parent.json").write_text(json.dumps({"elements": [elem]}))
        (path / "child.json").write_text(json.dumps(dict(parent="example:block/parent")))
        self.view["source"] = "assets/example/models/block/child.json"
        status = self.render()
        self.assertEqual(status["format"], "java")
        self.assertEqual(status["margin"], 0)
        hit = self.pick(x=32, y=8)["hit"]
        self.assertEqual(hit["path"], "/elements/0/faces/south")
        self.assertEqual(hit["bone"], "root")
        self.assertEqual(hit["cube"], "frame")
        self.assertEqual(hit["texel"], [1, 0])
        self.assertIsNone(self.pick(x=2, y=2)["hit"])

    def test_parents_and_animation(self):
        self.save([self.sheet(0)], parent="arm")
        path = self.root / self.view["source"]
        doc = json.loads(path.read_text())
        doc["minecraft:geometry"][0]["bones"].append(dict(name="arm", pivot=[0, 0, 0], rotation=[0, 0, 90]))
        path.write_text(json.dumps(doc))
        self.clip(dict(position={"0": [0, 0, 0], "2": {"vector": [-4, 0, 0]}}, scale=0.5))
        self.assertIsNotNone(self.pick(time=0)["hit"])
        self.assertIsNone(self.pick(time=0.5)["hit"])
        self.assertEqual(self.pick(time=0.5, y=16, bones=["rim"])["hit"]["bone"], "rim")
        self.assertEqual(self.render(time=2)["blank"], True)
        with self.assertRaises(RuntimeError):
            self.render(time=2.1)
        self.clip(dict(position={"0": {"vector": [0, 0, 0], "lerp_mode": "step"}, "2": [-4, 0, 0]}))
        self.assertIsNotNone(self.pick(time=1.99)["hit"])
        self.assertIsNone(self.pick(time=2)["hit"])

    def test_batch_and_camera_path(self):
        one = self.render(out="one", camera_path=[dict(yaw=n) for n in (0, 30, 60)], workers=1)
        many = self.render(out="many", format="frames", times=[0, 0, 0],
                           camera_path=[dict(yaw=n) for n in (0, 30, 60)], workers=3, preview=True)
        self.assertEqual(one["capture"]["frames"], 3)
        self.assertNotIn("png_base64", one)
        self.assertIn("many/capture.json", many["files"])
        self.assertEqual(self.render()["png_base64"], many["png_base64"])
        for i, (a, b) in enumerate(zip(one["frames"], many["frames"])):
            self.assertEqual((self.root / a).read_bytes(), (self.root / b).read_bytes())
            self.assertEqual((self.root / a).read_bytes(), base64.b64decode(self.render(yaw=i * 30)["png_base64"]))
        with self.assertRaises(RuntimeError):
            self.render(out="one", format="frames")
        with self.assertRaises(RuntimeError):
            self.render(out="bad", times=[0, 0], camera_path=[{}])
        self.assertFalse((self.root / "bad").exists())

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg needed to test movie output")
    def test_animation_video(self):
        self.clip(dict(rotation={"0": [0, 0, 0], "2": [0, 360, 0]}))
        movie = self.render(out="movie", format="both", fps=8, workers=2, preview=False)
        self.assertEqual(movie["capture"]["frames"], 16)
        self.assertEqual(movie["capture"]["last_time"], 1.875)
        self.assertEqual(movie["capture"]["duration"], 2)
        self.assertEqual(movie["capture"]["blank_frames"], [])
        self.assertNotIn("png_base64", movie)
        self.assertEqual((self.root / "movie/animation.mp4").read_bytes()[4:8], b"ftyp")
        self.assertTrue((self.root / "movie/animation.gif").read_bytes().startswith(b"GIF"))
        self.assertEqual((self.root / "movie/preview.png").read_bytes(), base64.b64decode(self.render()["png_base64"]))

    def test_checkpoint_roundtrip(self):
        plan = dict(format="frames", out="done", checkpoint="saved", max_new=2, workers=2,
                    camera_path=[dict(yaw=n) for n in (0, 30, 60, 90, 120)])
        first = self.render(**plan)
        self.assertFalse(first["capture"]["complete"])
        self.assertEqual(first["capture"]["remaining"], 3)
        self.assertEqual(first["files"], [])
        self.assertFalse((self.root / "done").exists())
        old = self.root / "saved/frame_0000.png"
        identity = old.stat().st_ino
        previous = old.read_bytes()
        with self.assertRaises(RuntimeError):
            self.render(**plan)
        second = self.render(**dict(plan, workers=1, resume=True))
        self.assertEqual((second["capture"]["captured"], second["capture"]["reused"]), (2, 2))
        end = self.render(**dict(plan, workers=4, resume=True, preview=True))
        self.assertTrue(end["capture"]["complete"])
        self.assertEqual(end["capture"]["remaining"], 0)
        self.assertEqual((end["capture"]["captured"], end["capture"]["reused"]), (1, 4))
        self.assertEqual(previous, base64.b64decode(end["png_base64"]))
        self.assertEqual(old.stat().st_ino, identity)
        full = self.render(format="frames", camera_path=plan["camera_path"], out="plain")
        self.assertEqual(end["capture"]["margin"], full["capture"]["margin"])
        for a, b in zip(end["frames"], full["frames"]):
            self.assertEqual((self.root / a).read_bytes(), (self.root / b).read_bytes())

    def test_checkpoint_integrity(self):
        self.clip(dict(rotation={"0": [0, 0, 0], "2": [0, 90, 0]}))
        plan = dict(times=[0, 0.5, 1, 1.5], checkpoint="cache", out="movie", max_new=1)
        self.render(**plan)
        for setting in (dict(yaw=1), dict(times=[0, 0.6, 1, 1.5]), dict(size=128)):
            with self.assertRaisesRegex(RuntimeError, "differ"):
                self.render(**{**plan, **setting, "resume": True})
        for item, replacement in [(self.view["source"], ("bar", "other")),
                                  ("clip.json", ("90", "91")), ("atlas.png", None)]:
            file = self.root / item
            old = file.read_bytes()
            if replacement:
                file.write_bytes(old.replace(*(v.encode() for v in replacement)))
            else:
                file.write_bytes((self.root / "glow.png").read_bytes())
            with self.assertRaisesRegex(RuntimeError, "differ"):
                self.render(**plan, resume=True)
            file.write_bytes(old)
        file = self.root / "cache/frame_0000.png"
        prior = file.read_bytes()
        file.write_bytes(prior + b"bad")
        with self.assertRaisesRegex(RuntimeError, "Checksum"):
            self.render(**plan, resume=True)
        self.assertEqual(file.read_bytes(), prior + b"bad")
        file.unlink()
        photo = self.render(**plan, resume=True)
        self.assertEqual(photo["capture"]["reused"], 0)
        self.assertEqual(file.read_bytes(), prior)
        self.assertFalse((self.root / "movie").exists())

    def test_checkpoint_boundaries(self):
        for opts in (dict(resume=True), dict(max_new=2), dict(checkpoint="dir", max_new=0),
                     dict(checkpoint="movie"), dict(checkpoint="movie/cache"),
                     dict(checkpoint="missing", resume=True), dict(checkpoint="../outside")):
            with self.subTest(opts=opts), self.assertRaises(RuntimeError):
                self.render(format="frames", out="movie", **opts)
        with self.assertRaises(RuntimeError):
            self.render(checkpoint="cache", out="test.png")
        self.assertFalse((self.root / "movie").exists())
        self.assertFalse((self.root / "dir").exists())
        args = dict(format="frames", out="dir/movie", times=[0], checkpoint="dir")
        with self.assertRaises(RuntimeError):
            self.render(**args)
        self.assertFalse((self.root / "dir").exists())

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg needed to test movie output")
    def test_checkpoint_movie(self):
        self.clip(dict(rotation={"0": [0, 0, 0], "2": [0, 360, 0]}))
        args = dict(checkpoint="cache", fps=8, workers=2, format="mp4", out="movie")
        first = self.render(**args, max_new=8)
        self.assertEqual(first["capture"]["remaining"], 8)
        final = self.render(**args, resume=True)
        self.assertEqual(final["capture"]["reused"], 8)
        self.assertEqual(final["capture"]["captured"], 8)
        self.assertEqual(final["capture"]["frames"], 16)
        self.assertTrue(final["capture"]["complete"])
        self.assertEqual((self.root / "movie/animation.mp4").read_bytes()[4:8], b"ftyp")
        again = self.render(**dict(args, resume=True, out="copy", format="frames"))
        self.assertEqual(again["capture"]["reused"], 16)
        self.assertEqual(again["capture"]["captured"], 0)
        self.assertEqual((self.root / "copy/frame_0000.png").read_bytes(), (self.root / "movie/preview.png").read_bytes())

    def test_invalid_animation(self):
        for channels in [dict(scale={"0": 1, "0.0": 2}), dict(scale={"0": float("inf")}),
                         dict(rotation={"0": dict(vector=[1, 2, 3], easing="random")}),
                         dict(position={"0": "expression"}), dict(position={"nan": [0, 0, 0]}),
                         dict(scale={"2.1": 1}), dict(rotation={}), dict(unknown=1)]:
            self.clip(channels)
            with self.subTest(channels=channels), self.assertRaises(RuntimeError):
                self.render(out="bad.png")
        self.assertFalse((self.root / "bad.png").exists())
        self.clip(dict(scale=1))
        self.assertFalse(self.render()["blank"])

    def test_failed_batch_cleanup(self):
        self.save([self.cube])
        self.clip(dict(scale={"0": 1, "1": 100000}, position={"0": [0, 0, 0], "1": [0, 0, 0]}))
        self.save([dict(self.cube, origin=[-40000, 0, 0])])
        old = set(self.root.iterdir())
        with self.assertRaises(RuntimeError):
            self.render(times=[0, 1], workers=2, out="bad")
        self.assertEqual(old, set(self.root.iterdir()))
        self.assertTrue(self.render(time=0)["blank"])

    def test_invalid_options(self):
        options = [dict(span=0), dict(pitch=-91), dict(size=63), dict(size=1537), dict(samples=0),
                   dict(size=1536, samples=4), dict(distance=-1), dict(distance=0), dict(gain=3),
                   dict(background="00000000"), dict(time=0.5), dict(center=[0, 0]),
                   dict(format="png", times=[0]), dict(format="frames", workers=0),
                   dict(format="frames", workers=9), dict(format="mp4", size=65), dict(bones=["missing"]),
                   dict(bones=["rim", "rim"]), dict(times=[]), dict(times=["0"]),
                   dict(times=[0] * 1921), dict(times=[0] * 1920, size=1536),
                   dict(format="gif", times=[0] * 961), dict(format="mp4", times=[0], fps=0),
                   dict(times=[0], camera_path=[dict(gain=0)]), dict(times=[0], camera_path=[dict(span=0)])]
        for i, options_i in enumerate(options):
            with self.subTest(case=i), self.assertRaises(RuntimeError):
                self.render(**options_i, out="bad")
        self.assertFalse((self.root / "bad").exists())
        for options_i in [dict(x=64), dict(y=-1), dict(limit=0), dict(sample=[1, 0]), dict(sample=[0, 0, 0])]:
            with self.assertRaises(RuntimeError):
                self.pick(**options_i)
        with self.assertRaises(RuntimeError):
            self.render(out="../outside.png")

    def test_invalid_geometry(self):
        for item, attrs in [(self.cube, dict(parent="rim")), (self.cube, dict(parent="missing")),
                            (dict(self.cube, uv=[4, 6]), {}), (dict(self.cube, size=[-1, 1, 1]), {}),
                            (dict(self.cube, rotation="x"), {})]:
            self.save([item], **attrs)
            with self.subTest(item=item, attrs=attrs), self.assertRaises(RuntimeError):
                self.render()
        self.save([dict(self.cube, origin=[-70001, -1, -1])])
        with self.assertRaisesRegex(RuntimeError, "center"):
            self.bb.call("render_offline", source=self.view["source"], texture=self.view["texture"])
        self.save([self.cube])
        self.bb.call("texture", width=4, height=4, out="other.png", preview=False)
        with self.assertRaises(RuntimeError):
            self.render(emission="other.png")

    def test_bad_embedded_data(self):
        src = ROOT / "workspace/copper_orbit/project/model.bbmodel"
        original = json.loads(src.read_text())
        doc = self.root / "invalid.bbmodel"
        for index in range(6):
            data = json.loads(json.dumps(original))
            if index == 0:
                data["elements"][0]["type"] = "mesh"
            if index == 1:
                data["outliner"][0]["children"].append("missing")
            if index == 2:
                data["textures"][0]["source"] = "file:///system/path.png"
            if index == 3:
                data["groups"][1]["name"] = data["groups"][0]["name"]
            if index == 4:
                data["elements"][1]["uuid"] = data["elements"][0]["uuid"]
            if index == 5:
                for animator in data["animations"][0]["animators"].values():
                    if animator.get("keyframes"):
                        animator["keyframes"][0]["data_points"][0]["x"] = "not numeric"
            doc.write_text(json.dumps(data))
            with self.subTest(case=index), self.assertRaises(RuntimeError):
                self.bb.call("render_offline", source=doc.name, animation="orbit", size=64)
        self.assertTrue(self.bb.call("status")["auto_open"])


    def clay_project(self, elements, embedded=False, box_uv=False):
        items = [dict(cube, type="cube", uuid=f"cube_{i}") for i, cube in enumerate(elements)]
        model = dict(meta=dict(format_version="5.0", model_format="java_block", box_uv=box_uv),
                     textures=[], elements=items, groups=[], outliner=[e["uuid"] for e in items])
        if embedded:
            png = base64.b64encode((self.root / "atlas.png").read_bytes()).decode()
            model.update(resolution=dict(width=8, height=8),
                         textures=[dict(internal=True, source="data:image/png;base64," + png)])
        self.view.pop("texture", None)
        self.view["source"] = "rim.bbmodel"
        path = self.root / self.view["source"]
        path.write_text(json.dumps(model))
        return path

    def test_clay_project(self):
        block = {"name": "rim", "from": [-24, -24, -8], "to": [24, 24, 8], "shade": False}
        path = self.clay_project([block])
        original = {p.name: p.read_bytes() for p in self.root.iterdir()}
        with self.assertRaises(RuntimeError):
            self.render()
        for yaw, pitch, side in ((0, 0, "south"), (90, 0, "east"), (-90, 0, "west"), (180, 0, "north"),
                                 (0, 90, "up"), (0, -90, "down")):
            result = self.bb.call("render_offline", source=path.name, clay="bAc0F5", size=64, samples=2,
                                  yaw=yaw, pitch=pitch)
            self.assertEqual((result["cubes"], result["faces"]), (1, 6))
            self.assertFalse(result["blank"])
            self.assertEqual(result["view"]["clay"], "bAc0F5")
            picked = self.bb.call("uv_pick", **result["view"], x=32, y=32, preview=True)
            self.assertNotIn("png_base64", picked)
            self.assertIsNone(picked["atlas"])
            self.assertEqual(picked["covered_samples"], 4)
            hit = picked["hit"]
            self.assertTrue(hit["clay"])
            self.assertEqual((hit["kind"], hit["cube"], hit["face"]), ("clay", "rim", side))
            self.assertEqual(hit["rgba"], [186, 192, 245, 255])
            self.assertEqual(hit["cube_path"], "/elements/0")
            for key in ("uv", "uv_source", "corners", "texel", "emission_rgba"):
                self.assertNotIn(key, hit)
        self.assertEqual(original, {p.name: p.read_bytes() for p in self.root.iterdir()})
        self.assertEqual(self.pixel(result), (186, 192, 245))
        self.clay_project([block], box_uv=True)
        self.assertEqual(self.render(clay="808080")["faces"], 6)

    def test_clay_mixed(self):
        rim = {"name": "rim", "from": [-1.5, -1, -0.5], "to": [-0.5, 1, 0.5], "shade": False}
        core = {"name": "core", "from": [0.5, -1, -0.5], "to": [1.5, 1, 0.5], "shade": False,
                "faces": {"south": {"texture": 0, "uv": [0, 0, 1, 1]}}}
        self.clay_project([rim, core], embedded=True)
        before = self.render(samples=2)
        self.assertEqual((before["cubes"], before["faces"]), (1, 1))
        result = self.render(clay="0088ff", samples=2)
        self.assertEqual((result["cubes"], result["faces"]), (2, 7))
        left = self.bb.call("uv_pick", **result["view"], x=16, y=32, preview=True)
        right = self.bb.call("uv_pick", **result["view"], x=48, y=32, preview=True)
        self.assertEqual((left["hit"]["kind"], left["atlas"]), ("clay", [8, 8]))
        self.assertNotIn("png_base64", left)
        self.assertEqual((right["hit"]["kind"], right["hit"]["texel"]), ("opaque", [0, 0]))
        self.assertEqual(right["hit"]["cube"], "core")
        self.assertIn("png_base64", right)
        self.assertEqual(self.pixel(result, (16, 32)), (0, 136, 255))
        self.assertEqual(self.pixel(result, (48, 32)), self.pixel(before, (48, 32)))
        self.assertEqual(self.pixel(result, (48, 32)), (255, 0, 0))

    def test_clay_partial(self):
        faces = dict(south={}, north=dict(texture=None), east=dict(texture=False),
                     up=dict(uv=[-12, 0, -10, 4]))
        cube = {"from": [-1, -1, -1], "to": [1, 1, 1], "faces": faces}
        self.clay_project([cube])
        self.assertEqual(self.render(clay="ffffff")["faces"], 3)
        for yaw, pitch, side in ((0, 0, "south"), (90, 0, "east"), (0, 90, "up")):
            self.assertEqual(self.pick(clay="ffffff", yaw=yaw, pitch=pitch)["hit"]["face"], side)
        for yaw, pitch in ((180, 0), (-90, 0), (0, -90)):
            self.assertIsNone(self.pick(clay="ffffff", yaw=yaw, pitch=pitch)["hit"])
        self.clay_project([dict(cube, faces={"south": {"texture": None}})])
        self.assertTrue(self.render(clay="ffffff")["blank"])
        self.assertIsNone(self.pick(clay="ffffff")["hit"])
        self.clay_project([dict(cube, faces={"south": {"uv": [0, 0, 1, 1]}})], embedded=True)
        self.assertEqual(self.pick()["hit"]["texel"], [0, 0])
        self.assertEqual(self.pick(clay="ffffff")["hit"]["kind"], "clay")

    def test_clay_layers(self):
        back = {"from": [-1, -1, -1], "to": [1, 1, -0.5], "shade": False}
        front = {"from": [-1, -1, 0], "to": [1, 1, 0.5], "shade": False,
                 "faces": {"south": {"texture": 0, "uv": [4, 0, 5, 1]}}}
        self.clay_project([back, front], embedded=True)
        hits = self.pick(clay="0000ff", preview=True)
        self.assertEqual([layer["kind"] for layer in hits["layers"]], ["translucent", "clay"])
        self.assertIn("png_base64", hits)
        self.assertEqual(self.pixel(self.render(clay="0000ff")), (128, 0, 127))
        front["faces"]["south"]["uv"] = [6, 0, 7, 1]
        self.clay_project([back, front], embedded=True)
        hit = self.pick(clay="0000ff", preview=True)
        self.assertEqual(hit["hit"]["kind"], "clay")
        self.assertNotIn("png_base64", hit)
        lit = self.pick(clay="0000ff", emission="glow.png")
        self.assertEqual([layer["kind"] for layer in lit["layers"]], ["emission", "clay"])
        self.assertEqual(self.pixel(self.render(clay="0000ff", emission="glow.png")), (81, 46, 255))

    def test_clay_java(self):
        self.view.update(source="java.json")
        self.view.pop("texture")
        path = self.root / self.view["source"]
        cube = {"from": [-1, -1, -1], "to": [1, 1, 1], "shade": False}
        path.write_text(json.dumps(dict(elements=[cube])))
        self.assertEqual(self.render(clay="8844aa")["faces"], 6)
        cube["faces"] = dict(south=dict(texture="#0", uv=[2, 0, 4, 2]), north={}, east=dict(texture=None))
        path.write_text(json.dumps(dict(elements=[cube])))
        self.view["texture"] = "atlas.png"
        self.assertEqual(self.render(clay="8844aa")["faces"], 2)
        self.assertEqual(self.pick(clay="8844aa")["hit"]["texel"], [1, 0])
        self.assertEqual(self.pick(clay="8844aa", yaw=180)["hit"]["kind"], "clay")
        self.assertIsNone(self.pick(clay="8844aa", yaw=90)["hit"])

    def test_clay_invalid(self):
        cube = {"from": [-1, -1, -1], "to": [1, 1, 1]}
        self.clay_project([cube])
        for value in (True, 123, "bbb", "bcgc43", "ff00ff00", "ff00ffff", "#aabbcc"):
            with self.subTest(value=value), self.assertRaises(RuntimeError):
                self.render(clay=value, out="invalid.png")
        with self.assertRaises(RuntimeError):
            self.pick(clay="445566", emission="glow.png")
        self.clay_project([dict(cube, faces=dict(south=dict(texture=0, uv=[0, 0, 1, 1])))])
        with self.assertRaises(RuntimeError):
            self.render(clay="112233", out="invalid.png")
        self.assertFalse((self.root / "invalid.png").exists())

    def test_clay_checkpoint(self):
        self.clay_project([{"from": [-1, -1, -1], "to": [1, 1, 1]}])
        settings = dict(out="frames", clay="8877aa", camera_path=[dict(yaw=n) for n in (0, 30, 60)],
                        format="frames", checkpoint="progress")
        first = self.render(**settings, max_new=1)
        self.assertEqual(first["capture"]["remaining"], 2)
        with self.assertRaisesRegex(RuntimeError, "differ"):
            self.render(**dict(settings, clay="8877ab", resume=True))
        restored = self.render(**settings, resume=True)
        self.assertEqual(restored["capture"]["reused"], 1)
        for idx, frame in enumerate(restored["frames"]):
            expected = self.render(yaw=30*idx, clay="8877aa")["png_base64"]
            self.assertEqual((self.root / frame).read_bytes(), base64.b64decode(expected))

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg needed to test movie output")
    def test_clay_movie(self):
        self.clay_project([{"from": [-1, -1, -1], "to": [1, 1, 1]}])
        movie = self.render(out="clay_movie", format="mp4", clay="a5a4a7",
                            camera_path=[dict(yaw=n) for n in (0, 25, 50)])
        self.assertEqual(movie["capture"]["blank_frames"], [])
        self.assertEqual((self.root / "clay_movie/animation.mp4").read_bytes()[4:8], b"ftyp")

if __name__ == "__main__":
    unittest.main()

