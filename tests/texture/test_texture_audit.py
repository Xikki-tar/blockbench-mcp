import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class TextureAuditTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertIn("texture_audit", self.bb.call("status")["offline"])
        self.args = dict(source="model.geo.json", texture="base.png")

    def save_geometry(self, bones, width=8, height=2):
        desc = dict(texture_width=width, texture_height=height)
        model = {"minecraft:geometry": [dict(description=desc, bones=bones)]}
        (self.root / self.args["source"]).write_text(json.dumps(model))

    def paint(self, name, width, height, pixels=(), background="000000"):
        edits = [dict(op="pixel", x=x, y=y, color=color) for x, y, color in pixels]
        self.bb.call("texture", width=width, height=height, out=name, preview=False,
                     background=background, operations=edits)

    def test_emission_masks(self):
        cubes = [dict(name=name, size=[width, 1, 1], uv={"south": {"uv": [x, 0]}})
                 for name, x, width in [("metal", 0, 2), ("halo", 2, 1), ("glass", 3, 1),
                                        ("empty", 4, 1), ("link", 5, 2)]]
        self.save_geometry([dict(name="ring", cubes=cubes)], height=1)
        base = ["f00a0a", "fffaff", "ffffff00", "ffffff80", "00000000", "ffffff", "00000000", "ffffff"]
        light = ["140000", "010500", "ffffff", "ffffff7f", "ffffff00", "ffffff00", "000000", "ffffff"]
        for path, row in (("base.png", base), ("light.png", light)):
            self.paint(path, 8, 1, [(i, 0, color) for i, color in enumerate(row)])
        report = self.bb.call("texture_audit", **self.args, emission="light.png")
        self.assertEqual(report["used_pixels"], 7)
        self.assertIsNone(report["changes"])
        alpha = report["alpha"]
        self.assertEqual((alpha["opaque_pixels"], alpha["partial_pixels"], alpha["transparent_pixels"]), (3, 1, 3))
        self.assertEqual(alpha["faces"], dict(opaque=1, emission_only=1, translucent=1, empty=1, cutout=1))
        glow = report["emission"]
        self.assertEqual((glow["lit_pixels"], glow["emission_only_pixels"]), (4, 1))
        self.assertEqual((glow["clipped_pixels"], glow["clipped_white_pixels"]), (2, 1))
        self.assertEqual(glow["clipped_channels"], [2, 0, 0])
        self.assertEqual(glow["clipped_faces"], 1)
        self.assertEqual(glow["examples"][0]["cube"], "metal")
        dark = self.bb.call("texture_audit", **self.args, emission="light.png", gain=0)
        self.assertEqual(dark["emission"]["clipped_pixels"], 0)
        self.assertEqual(dark["emission"]["lit_pixels"], 4)
        bright = self.bb.call("texture_audit", **self.args, emission="light.png", gain=2)
        self.assertEqual(bright["emission"]["clipped_channels"], [4, 3, 2])
        self.assertEqual(bright["emission"]["clipped_white_pixels"], 3)

    def test_reference_regions(self):
        wide = dict(name="plate", size=[3, 1, 1], uv={"south": {"uv": [0, 0]}})
        reverse = dict(name="cap", size=[3, 1, 1], uv={"up": {"uv": [3, 1], "uv_size": [-3, -1]}})
        overlap = dict(name="clip", size=[2, 1, 1], uv={"south": {"uv": [2.5, 0]}})
        self.save_geometry([dict(name="north", cubes=[wide, reverse]), dict(name="south", cubes=[overlap])])
        self.paint("old.png", 8, 2)
        self.paint("base.png", 8, 2, [(1, 0, "aa0000"), (2, 0, "0000007f"), (7, 1, "ff00ff00")])
        args = dict(self.args, reference="old.png")
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        full = self.bb.call("texture_audit", **args)
        self.assertEqual((full["used_pixels"], full["shared_pixels"]), (5, 3))
        self.assertEqual(full["rectangles"], 2)
        self.assertIsNone(full["emission"])
        self.assertFalse(full["truncated"])
        changes = full["changes"]
        self.assertEqual((changes["pixels"], changes["rgb_pixels"], changes["alpha_pixels"]), (3, 2, 2))
        self.assertEqual((changes["used_pixels"], changes["shared_pixels"], changes["unused_pixels"]), (2, 2, 1))
        self.assertEqual(changes["used_bounds"], [1, 0, 3, 1])
        self.assertEqual(changes["unused_bounds"], [7, 1, 8, 2])
        self.assertEqual((changes["faces"], changes["bone_count"]), (3, 2))
        self.assertEqual([(b["bone"], b["faces"]) for b in changes["bones"]], [("north", 2), ("south", 1)])
        touched = {item["cube"]: item["changed_pixels"] for item in changes["examples"]}
        self.assertEqual(touched, {"plate": 2, "cap": 2, "clip": 1})
        self.assertEqual([item["same_rect_faces"] for item in changes["examples"]], [2, 1, 2])
        self.assertEqual([item["cube"] for item in changes["examples"][:2]], ["plate", "clip"])
        small = self.bb.call("texture_audit", **args, limit=1)
        self.assertTrue(small["truncated"])
        self.assertEqual(small["changes"]["faces"], 3)
        self.assertEqual(len(small["changes"]["bones"]), 1)
        self.assertEqual(small["changes"]["examples"], changes["examples"][:1])
        self.assertEqual(full, self.bb.call("texture_audit", **args))
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_hd_density(self):
        uv = dict(south={"uv": [0, 0], "uv_size": [1, 2], "uv_rotation": 90},
                  north={"uv": [3, 2], "uv_size": [-2, -1]}, east={"uv": [4, 0]},
                  west={"uv": [5, 0], "uv_size": [1.1, 1]}, up={"uv": [0, 2], "uv_size": [4, 2]})
        self.save_geometry([dict(name="frame", cubes=[dict(size=[2, 1, 1], uv=uv)])], height=4)
        self.paint("base.png", 16, 8)
        density = self.bb.call("texture_audit", **self.args)["density"]
        self.assertEqual((density["target"], density["source"], density["outlier_faces"]), (2, "median", 1))
        self.assertEqual(density["examples"][0]["density"], [4, 4])
        self.assertTrue(density["examples"][0]["face"].endswith("/up"))
        strict = self.bb.call("texture_audit", **self.args, density=2, tolerance=0)["density"]
        self.assertEqual((strict["source"], strict["outlier_faces"]), ("explicit", 2))
        self.assertTrue(strict["examples"][1]["face"].endswith("/west"))
        self.assertEqual(self.bb.call("texture_audit", **self.args, tolerance=1)["density"]["outlier_faces"], 0)

    def test_java_parent(self):
        folder = self.root / "assets/example/models/block"
        folder.mkdir(parents=True)
        faces = {"south": {"texture": "#a", "uv": [0, 0, 16, 16], "rotation": 90}}
        element = {"name": "frame", "from": [0, 0, 0], "to": [16, 16, 16], "faces": faces}
        (folder / "main.json").write_text(json.dumps({"elements": [element]}))
        (folder / "child.json").write_text(json.dumps({"parent": "example:block/main"}))
        self.paint("base.png", 32, 16)
        result = self.bb.call("texture_audit", source="assets/example/models/block/child.json",
                              texture="base.png", density=1)
        self.assertEqual((result["format"], result["faces"], result["used_pixels"]), ("java", 1, 512))
        face = result["density"]["examples"][0]
        self.assertEqual((face["element"], face["face"], face["density"]),
                         ("frame", "/elements/0/faces/south", [1, 2]))

    def test_box_uv(self):
        self.save_geometry([dict(name="frame", mirror=True, cubes=[dict(size=[2, 2, 2], uv=[0, 0])])], height=4)
        self.paint("old.png", 8, 4)
        self.paint("base.png", 8, 4, [(5, 3, "ff8040")])
        report = self.bb.call("texture_audit", **self.args, reference="old.png")
        self.assertEqual((report["faces"], report["used_pixels"], report["shared_pixels"]), (6, 24, 0))
        side = report["changes"]["examples"][0]
        self.assertTrue(side["face"].endswith("/uv/east"))
        self.assertEqual(side["changed_bounds"], [5, 3, 6, 4])
        same = self.bb.call("texture_audit", **self.args, reference="base.png")
        self.assertEqual(same["changes"]["pixels"], 0)
        self.assertIsNone(same["changes"]["used_bounds"])

    def test_project_box(self):
        source = "mount.bbmodel"
        image = self.bb.call("texture", width=24, height=12, background="000000", operations=[
            dict(op="pixel", x=15, y=8, color="f04020")
        ])
        self.paint("before.png", 24, 12)
        cube = {"uuid": "active", "type": "cube", "name": "cap", "from": [0, 0, 0], "to": [2, 2, 2],
                "uv_offset": [2, 1], "mirror_uv": True}
        project = dict(meta=dict(model_format="bedrock", box_uv=True), resolution=dict(width=16, height=16),
                       textures=[dict(uv_width=12, uv_height=6, source="data:image/png;base64," + image["png_base64"])],
                       groups=[dict(uuid="unused", name="mount"), dict(uuid="g", name="mount")],
                       outliner=[dict(uuid="g", children=["hidden", "active"])],
                       elements=[dict(cube, uuid="hidden", visibility=False), cube])
        (self.root / source).write_text(json.dumps(project))
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        result = self.bb.call("texture_audit", source=source, reference="before.png")
        self.assertEqual((result["format"], result["cubes"], result["faces"]), ("bbmodel", 1, 6))
        self.assertEqual((result["texture_size"], result["used_pixels"], result["density"]["target"]),
                         ([24, 12], 96, 2))
        self.assertEqual(result["changes"]["bones"], [dict(path="/groups/1", bone="mount", faces=1)])
        face = result["changes"]["examples"][0]
        self.assertEqual((face["bone"], face["cube"], face["index"]), ("mount", "cap", 1))
        self.assertEqual((face["face"], face["rect"]), ("/elements/1/faces/east", [12, 6, 16, 10]))
        self.assertTrue(face["box_uv"])
        self.assertEqual(face["uv_source"], "/elements/1/uv_offset")
        override = self.bb.call("texture_audit", source=source, texture="before.png", reference="before.png")
        self.assertEqual(override["changes"]["pixels"], 0)
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_project_faces(self):
        source = "legacy.bbmodel"
        cube = {"uuid": "a", "type": "cube", "name": "band", "from": [0, 0, 0], "to": [2, 1, 1],
                "faces": {"south": {"uv": [2, 0, 3, 2], "rotation": 90, "texture": 0},
                          "north": {"uv": [6, 0, 12, 12], "texture": None}}}
        group = dict(uuid="inner", name="rim", children=["a"])
        project = dict(meta=dict(model_format="free"), resolution=dict(width=8, height=2), elements=[cube],
                       outliner=[dict(uuid="outer", name="ring", children=[group])])
        (self.root / source).write_text(json.dumps(project))
        self.paint("base.png", 8, 2, [(2, 1, "ff9955")])
        self.paint("old.png", 8, 2)
        self.paint("glow.png", 8, 2, [(2, 1, "cc0000")])
        report = self.bb.call("texture_audit", source=source, texture="base.png",
                              emission="glow.png", reference="old.png")
        self.assertEqual((report["faces"], report["invalid_faces"], report["used_pixels"]), (1, 0, 2))
        self.assertEqual(report["changes"]["bones"], [dict(path="/outliner/0/children/0", bone="rim", faces=1)])
        side = report["emission"]["examples"][0]
        self.assertEqual(side["face"], "/elements/0/faces/south")
        self.assertEqual(side["uv_source"], "/elements/0/faces/south/uv")
        self.assertEqual((side["cube"], side["bone"], side["density"]), ("band", "rim", [1, 1]))
        self.assertFalse(side["box_uv"])

    def test_missing_atlas(self):
        source = "sample.bbmodel"
        cube = {"type": "cube", "uuid": "a", "from": [0, 0, 0], "to": [1, 1, 1],
                "faces": {"north": {"uv": [0, 0, 1, 1], "texture": 0}}}
        project = dict(meta=dict(model_format="free"), resolution=dict(width=8, height=2),
                       elements=[cube], outliner=["a"])
        for textures in ([], [dict(path="base.png")], [dict(source="data:image/png;base64,??")],
                         [dict(source="data:image/png;base64,AA==")] * 2):
            (self.root / source).write_text(json.dumps(dict(project, textures=textures)))
            with self.subTest(textures=textures), self.assertRaises(RuntimeError):
                self.bb.call("texture_audit", source=source)
        self.save_geometry([dict(name="root", cubes=[dict(size=[1, 1, 1], uv=[0, 0])])])
        (self.root / "model.json").write_text(json.dumps(dict(elements=[cube])))
        for path in (self.args["source"], "model.json"):
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                self.bb.call("texture_audit", source=path)

    def test_subpixel_uv(self):
        uv = {"west": {"uv": [0, 0], "uv_size": [2.000000000000001, 1]},
              "south": {"uv": [3, 0], "uv_size": [0.045, 0.82]}}
        self.save_geometry([dict(name="beam", cubes=[dict(size=[1, 1, 2], uv=uv)])])
        self.paint("old.png", 8, 2)
        self.paint("base.png", 8, 2, [(2, 0, "aa0000"), (3, 0, "dd00ff")])
        report = self.bb.call("texture_audit", **self.args, reference="old.png")
        self.assertEqual((report["used_pixels"], report["invalid_faces"]), (3, 0))
        self.assertEqual(report["changes"]["unused_bounds"], [2, 0, 3, 1])
        self.assertEqual(report["changes"]["examples"][0]["rect"], [3, 0, 4, 1])

    def test_invalid_faces(self):
        uv = {"north": {"uv": [8, 0]}, "south": {"uv": [0, 0], "uv_size": [2, 0]}}
        self.save_geometry([dict(name="frame", cubes=[dict(size=[2, 1, 1], uv=uv)])])
        self.paint("base.png", 8, 2)
        result = self.bb.call("texture_audit", **self.args)
        self.assertEqual((result["faces"], result["invalid_faces"], result["used_pixels"]), (2, 2, 0))
        self.assertEqual([x["type"] for x in result["invalid_examples"]], ["out_of_bounds", "degenerate"])
        self.assertIsNone(result["density"]["target"])
        limited = self.bb.call("texture_audit", **self.args, limit=1)
        self.assertEqual(len(limited["invalid_examples"]), 1)
        self.assertTrue(limited["truncated"])

    def test_region_budget(self):
        cube = dict(size=[512, 512, 1], uv={"south": {"uv": [0, 0]}})
        self.save_geometry([dict(name="atlas", cubes=[cube] * 160)], 512, 512)
        self.paint("base.png", 512, 512)
        result = self.bb.call("texture_audit", **self.args)
        self.assertEqual((result["faces"], result["shared_pixels"]), (160, 512 * 512))
        distinct = [dict(cube, size=[512 - i, 512, 1]) for i in range(160)]
        self.save_geometry([dict(name="atlas", cubes=distinct)], 512, 512)
        with self.assertRaisesRegex(RuntimeError, "32 million"):
            self.bb.call("texture_audit", **self.args)

    def test_invalid_options(self):
        self.save_geometry([dict(name="body", cubes=[dict(size=[1, 1, 1], uv=[0, 0])])])
        self.paint("base.png", 8, 2)
        self.paint("small.png", 4, 1)
        for options in (dict(reference="small.png"), dict(emission="small.png"), dict(texture="../base.png"),
                        dict(density=0), dict(density=65537), dict(limit=0), dict(limit=101),
                        dict(tolerance=-0.1), dict(tolerance=1.1), dict(gain=-1), dict(gain=2.1),
                        dict(project="editor"), dict(out="unwanted.png")):
            with self.subTest(options=options), self.assertRaises(RuntimeError):
                self.bb.call("texture_audit", **{**self.args, **options})
        self.assertFalse((self.root / "unwanted.png").exists())
