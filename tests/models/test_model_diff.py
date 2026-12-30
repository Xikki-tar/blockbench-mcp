import base64
import copy
import io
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


class ModelDiffTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertIn("model_diff", self.bb.call("status")["offline"])
        self.args = dict(source="a.geo.json", target="b.geo.json")
        self.cap = dict(name="cap", origin=[-24, 47, 56], size=[4.5, 5, 16], uv={
            "south": dict(uv=[396, 34], uv_size=[9, 10]),
            "up": dict(uv=[441, 34], uv_size=[9, 32]),
        })

    def save_pair(self, old, new):
        for path, bones in zip(self.args.values(), [old, new], strict=True):
            desc = dict(texture_width=512, texture_height=512)
            self.bb.call("model_save", out=path, model={"minecraft:geometry": [dict(description=desc, bones=bones)]})

    def compare(self, **options):
        return self.bb.call("model_diff", **{**self.args, **options})

    def test_permutation(self):
        base = dict(origin=[1, 2, 3], size=[1, 2, 3], uv=[0, 0])
        left = [dict(name="joint", cubes=[self.cap, base, dict(self.cap, origin=[3, 5, 7])]),
                dict(name="joint", cubes=[dict(base, name=""), base, dict(base, uv=[0, 2])]),
                dict(name="root")]
        right = copy.deepcopy(left[::-1])
        for node in right:
            node.get("cubes", []).reverse()
        right[1]["cubes"][1]["name"] = ""
        self.save_pair(left, right)
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        report = self.compare()
        self.assertTrue(report["equal"], report)
        self.assertEqual(report["source"], dict(bones=3, cubes=6, faces=28))
        self.assertEqual(report["target"], report["source"])
        self.assertEqual(report["changes"], [])
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_categories(self):
        old = [dict(name="saddle", parent="root", cubes=[self.cap, dict(self.cap, origin=[4, 5, 6])]),
               dict(name="root"), dict(name="removed", cubes=[self.cap])]
        new = [dict(name="root"), dict(name="saddle", cubes=[copy.deepcopy(c) for c in old[0]["cubes"][::-1]]),
               dict(name="added", cubes=[self.cap])]
        new[1]["cubes"][0]["rotation"] = [90, 0, 0]
        faces = new[1]["cubes"][1]["uv"]
        faces["south"].update(uv=[397, 34], uv_rotation=90, material_instance="steel")
        faces["north"] = faces.pop("up")
        self.save_pair(old, new)
        report = self.compare()
        self.assertFalse(report["equal"])
        for group in ("bones", "geometry", "surfaces"):
            self.assertEqual(report["counts"][group], dict(added=1, removed=1, changed=1))
        self.assertEqual(report["counts"]["uv"], dict(added=0, removed=0, changed=1))
        self.assertEqual(report["change_count"], 10)
        uv, = [e for e in report["changes"] if e["category"] == "uv"]
        self.assertEqual((uv["bone"], uv["cube"], uv["face"]), ("saddle", "cap", "south"))
        self.assertEqual((uv["source_bone"], uv["target_bone"], uv["source_cube"], uv["target_cube"]), (0, 1, 0, 1))
        self.assertEqual(uv["fields"][0], dict(field="uv", before=[396, 34], after=[397, 34]))
        for limit in (0, 1, 10, 256):
            sample = self.compare(limit=limit)
            self.assertEqual(sample["counts"], report["counts"])
            self.assertEqual(sample["changes"], report["changes"][:limit])
            self.assertEqual(sample["truncated"], limit < 10)

    def test_epsilon(self):
        old = [dict(name="a", pivot=[0, 1, 2], cubes=[dict(self.cap, uv=[1, 2])])]
        new = [dict(name="a", pivot=[0.0000005, 1, 2], cubes=[dict(self.cap, uv=[1, 2.0000005])])]
        self.save_pair(old, new)
        self.assertTrue(self.compare()["equal"])
        report = self.compare(epsilon=0)
        self.assertEqual(report["change_count"], 2)
        self.assertEqual(report["counts"]["bones"]["changed"], 1)
        self.assertEqual(report["counts"]["uv"]["changed"], 1)

    def test_duplicate_coordinates(self):
        old = [dict(origin=[0, y, 0], size=[1, 1, 1]) for y in range(100)]
        new = [dict(cube, origin=[(50-y)*1e-8, y, 0]) for y, cube in enumerate(old)]
        self.save_pair([dict(name="links", cubes=old)], [dict(name="links", cubes=new[::-1])])
        self.assertTrue(self.compare()["equal"])

    def test_many_parts(self):
        left = [dict(origin=[x, 0, 0], size=[1, 1, 1], uv=[0, 0]) for x in range(4096)]
        right = copy.deepcopy(left[::-1])
        right[512].update(uv=[0, 1], mirror=True)
        right.insert(0, dict(left[0], origin=[-1, 0, 0]))
        self.save_pair([dict(name="tiles", cubes=left)], [dict(name="tiles", cubes=right)])
        report = self.compare()
        self.assertEqual(report["change_count"], 2)
        self.assertEqual(report["counts"]["geometry"]["added"], 1)
        uv, = [e for e in report["changes"] if e["category"] == "uv"]
        self.assertEqual((uv["source_cube"], uv["target_cube"]), (3583, 513))
        self.assertEqual(uv["field_count"], 2)

    def test_java(self):
        base = "assets/test/models/block/"
        self.args = dict(source=base + "one.json", target=base + "two.json")
        face = dict(texture="#main", uv=[0, 0, 16, 16])
        panel = {"from": [0, 0, 0], "to": [16, 16, 16], "faces": {"south": face}}
        self.bb.call("model_save", model=dict(elements=[panel], textures=dict(main="test:block/a")),
                     out=base + "base.json")
        self.bb.call("model_save", model=dict(parent="test:block/base"), out=self.args["source"])
        panel["faces"]["south"] = dict(face, rotation=90, tintindex=1)
        self.bb.call("model_save", model=dict(elements=[panel], textures=dict(main="test:block/b"),
                                               display={"fixed": {"scale": [1, 1, 1]}}), out=self.args["target"])
        report = self.compare()
        self.assertEqual(report["format"], "java")
        self.assertEqual(report["source"], dict(bones=0, cubes=1, faces=1))
        self.assertEqual(report["counts"]["surfaces"]["changed"], 2)
        self.assertEqual(report["counts"]["uv"]["changed"], 1)
        self.assertEqual(report["counts"]["metadata"]["changed"], 1)
        self.assertEqual(report["change_count"], 4)

    def test_animations(self):
        self.save_pair([dict(name="shield")], [dict(name="shield")])
        start = {"0.000": [0, 0, 0], "1.5": dict(vector=[0, 360, 0])}
        track = dict(rotation=start, position=[0, 0, 0])
        clip = dict(loop=True, animation_length=1.5, bones=dict(shield=track))
        self.bb.call("model_save", model=dict(animations=dict(spin=clip)), out="a.animation.json")
        start["0"] = start.pop("0.000")
        start["1.5000001"] = start.pop("1.5")
        self.bb.call("model_save", model=dict(animations=dict(spin=clip)), out="same.animation.json")
        args = dict(animations="a.animation.json", target_animations="same.animation.json")
        self.assertTrue(self.compare(**args)["equal"])
        self.assertFalse(self.compare(**args, epsilon=0)["equal"])
        start["1.5000001"]["vector"][1] = -360
        clip["loop"] = False
        track.pop("position")
        track["scale"] = 1
        self.bb.call("model_save", model=dict(animations=dict(spin=clip, new={"bones": {}})),
                     out="changed.animation.json")
        report = self.compare(animations="a.animation.json", target_animations="changed.animation.json")
        self.assertEqual(report["counts"]["animations"], dict(added=2, removed=1, changed=2))
        self.assertEqual((report["source"]["animations"], report["target"]["animations"]), (1, 2))
        motion, = [d for d in report["changes"] if d.get("channel") == "rotation"]
        self.assertEqual(motion["different_keys"], 1)
        self.assertEqual(motion["first_key"]["before"]["value"], [0, 360, 0])
        self.assertEqual(motion["first_key"]["after"]["value"], [0, -360, 0])
        start["0.00"] = [0, 0, 0]
        self.bb.call("model_save", model=dict(animations=dict(spin=clip)), out="ambiguous.animation.json")
        with self.assertRaises(RuntimeError):
            self.compare(animations="a.animation.json", target_animations="ambiguous.animation.json")

    def test_mask(self):
        self.save_pair([], [])
        for name, changes in (("a", []), ("b", [dict(op="pixel", x=1, y=1, color="11223300"),
                                                dict(op="pixel", x=2, y=0, color="002233ff")])):
            self.bb.call("texture", width=4, height=2, background="112233ff", operations=changes,
                         out=name + ".png", preview=False)
        report = self.compare(texture="a.png", target_texture="b.png", mask=True, limit=0)
        self.assertEqual(report["texture"]["changed_pixels"], 2)
        self.assertEqual(report["texture"]["bounds"], [1, 0, 3, 2])
        self.assertEqual(report["changes"], [])
        self.assertEqual(report["counts"]["texture"]["changed"], 1)
        self.assertEqual(report["change_count"], 1)
        self.assertTrue(report["truncated"])
        if Image is not None:
            with Image.open(io.BytesIO(base64.b64decode(report["png_base64"]))) as image:
                self.assertEqual(image.size, (4, 2))
                self.assertEqual(image.getpixel((1, 1)), (255, 64, 160, 255))
                self.assertEqual(image.getpixel((2, 0)), (255, 64, 160, 255))
                self.assertEqual(image.getpixel((0, 0)), (0, 0, 0, 0))
        same = self.compare(texture="a.png", target_texture="a.png")
        self.assertTrue(same["equal"])
        self.assertIsNone(same["texture"]["bounds"])
        self.assertNotIn("png_base64", same)
        self.bb.call("texture", width=2, height=3, background="112233ff", out="c.png", preview=False)
        resized = self.compare(texture="a.png", target_texture="c.png")
        self.assertEqual(resized["texture"]["changed_pixels"], 6)
        self.assertEqual(resized["texture"]["bounds"], [0, 0, 4, 3])

    def test_invalid_inputs(self):
        self.save_pair([], [])
        self.bb.call("model_save", model=dict(elements=[]), out="java.json")
        self.bb.call("model_save", model={"minecraft:geometry": [{}, {}]}, out="multi.geo.json")
        self.bb.call("model_save", model={"minecraft:geometry": [{"bones": [dict(cubes=[dict(uv=1)])]}]},
                     out="broken.geo.json")
        (self.root / "link.geo.json").symlink_to(self.root / self.args["target"])
        for patch in (dict(limit=257), dict(limit=-1), dict(mask=True), dict(mask=1), dict(epsilon=-0.1),
                      dict(epsilon=1.1), dict(animations="a.geo.json"), dict(target_texture="a.png"),
                      dict(animations="a.geo.json", target_animations="a.geo.json"), dict(target="java.json"),
                      dict(source="multi.geo.json"), dict(source="broken.geo.json"), dict(target="../b.geo.json"),
                      dict(target="link.geo.json"), dict(out="not_written.png")):
            with self.subTest(patch=patch), self.assertRaises(RuntimeError):
                self.compare(**patch)
        self.assertFalse((self.root / "not_written.png").exists())

    def project(self, suffix, paint=False):
        root, arm, one, two, loose, atlas = [name + suffix for name in ("root", "arm", "one", "two", "loose", "atlas")]
        pixels = [dict(op="pixel", color="11223300", x=1, y=0)] if paint else []
        png = self.bb.call("texture", width=2, height=2, background="112233", operations=pixels)
        texture = dict(uuid=atlas, internal=True, source="data:image/png;base64," + png["png_base64"],
                       path="../unused_" + suffix + ".png")
        first = {"name": "", "uuid": one, "type": "cube", "visibility": False,
                 "from": [1, 0, 0], "to": [2, 1, 1], "faces": {"south": dict(texture=atlas, uv=[0, 0, 1, 1]),
                                                               "east": dict(texture=None, uv=[0, 0, 0, 0])}}
        second = {"uuid": two, "type": "cube", "from": [2, 0, 0], "to": [3, 1, 1],
                  "faces": {"south": dict(texture=0, uv=[0, 0, 1, 1])}}
        child = dict(uuid=arm, name="arm", origin=[0, 1, 0], visibility=False)
        group = dict(uuid=root, name="base", origin=[0, 0, 0])
        frames = [dict(uuid="frame_" + suffix + str(i), channel="rotation", time=i,
                       data_points=[dict(x="0", y=str(i*360), z=0)]) for i in range(2)]
        clip = dict(uuid="spin_" + suffix, name="spin", length=1, loop="loop",
                    animators={arm: dict(type="bone", name="arm", keyframes=frames)})
        return dict(meta=dict(model_format="geckolib_model"), name="sample", textures=[texture],
                    groups=[group, child], outliner=[dict(uuid=root, children=[dict(uuid=arm, children=[one, two])]), loose],
                    elements=[first, second, dict(second, uuid=loose, name="free")], animations=[clip])

    def save_projects(self, a, b):
        self.args = dict(source="before.bbmodel", target="after.bbmodel")
        self.bb.call("model_save", model=a, out=self.args["source"])
        self.bb.call("model_save", model=b, out=self.args["target"])

    def test_project_identity(self):
        a, b = self.project("old"), self.project("new")
        b["groups"].reverse()
        b["elements"].reverse()
        b["elements"][2]["faces"]["south"]["texture"] = 0
        b["outliner"][0]["children"][0]["children"].reverse()
        b["outliner"][0]["isOpen"] = True
        b["animations"][0]["selected"] = True
        frames = b["animations"][0]["animators"]["armnew"]["keyframes"]
        frames.reverse()
        frames[0]["data_points"][0]["y"] = 360.0000005
        self.save_projects(a, b)
        before = {p.name: p.read_bytes() for p in self.root.iterdir()}
        report = self.compare()
        self.assertTrue(report["equal"], report)
        self.assertEqual(report["format"], "bbmodel")
        self.assertEqual(report["source"], dict(bones=2, cubes=3, faces=3, animations=1))
        self.assertEqual(report["source"], report["target"])
        self.assertEqual(report["texture"]["changed_pixels"], 0)
        self.assertEqual(self.compare(epsilon=0)["counts"]["animations"]["changed"], 1)
        self.assertEqual(before, {p.name: p.read_bytes() for p in self.root.iterdir()})

    def test_project_changes(self):
        a, b = self.project("a"), self.project("b", paint=True)
        b["outliner"].append(b["outliner"][0]["children"].pop())
        b["elements"][0]["to"][0] += 0.25
        b["elements"][0]["faces"]["south"].update(rotation=90, uv=[1, 0, 2, 1])
        b["elements"][2]["faces"] = {}
        frames = b["animations"][0]["animators"]["armb"]["keyframes"]
        frames[1]["data_points"][0]["y"] = "-360"
        self.save_projects(a, b)
        report = self.compare(mask=True)
        self.assertEqual(report["change_count"], 6)
        changes = {item["category"]: item for item in report["changes"]}
        self.assertEqual(changes["bones"]["fields"], [dict(field="parent", before="base")])
        self.assertEqual(changes["geometry"]["source_cube"], 0)
        self.assertEqual(changes["geometry"]["bone"], "arm")
        self.assertEqual(changes["surfaces"]["kind"], "removed")
        self.assertEqual(changes["uv"]["face"], "south")
        first = changes["animations"]["first_key"]
        self.assertEqual(first["before"]["value"], [0, 360, 0])
        self.assertEqual(first["after"]["value"], [0, -360, 0])
        self.assertEqual(report["texture"]["changed_pixels"], 1)
        self.assertEqual(report["texture"]["bounds"], [1, 0, 2, 1])
        self.assertIn("png_base64", report)
        if Image is not None:
            with Image.open(io.BytesIO(base64.b64decode(report["png_base64"]))) as mask:
                self.assertEqual(mask.getpixel((1, 0)), (255, 64, 160, 255))
                self.assertEqual(mask.getpixel((0, 0)), (0, 0, 0, 0))

    def test_project_inline(self):
        a, b = self.project("a"), self.project("b")
        for doc in (a, b):
            cube = doc["elements"][0]
            cube.pop("faces")
            cube.update(box_uv=True, uv_offset=[0, 0])
        group, child = b.pop("groups")
        node = b["outliner"][0]
        node.update(group)
        node["children"][0].update(child)
        b["elements"][0]["uv_offset"] = [0, 1]
        b["animations"][0]["animators"]["armb"]["keyframes"][1]["interpolation"] = "step"
        self.save_projects(a, b)
        report = self.compare()
        self.assertEqual(report["change_count"], 2)
        self.assertEqual(report["counts"]["uv"]["changed"], 1)
        self.assertEqual(report["counts"]["animations"]["changed"], 1)
        self.assertEqual(report["source"]["faces"], 8)
        self.assertEqual(report["changes"][1]["first_key"]["fields"], ["interpolation"])

    def test_bad_projects(self):
        original = self.project("a")
        self.save_projects(original, self.project("b"))
        self.bb.call("texture", width=2, height=2, out="external.png", preview=False)
        cases = [
            (["textures"], []), (["textures"], original["textures"] * 2),
            (["textures", 0, "source"], "external.png"), (["textures", 0, "layers_enabled"], True),
            (["elements", 0, "faces", "south", "texture"], 2), (["elements", 0, "type"], "mesh"),
            (["elements", 0, "uuid"], "twoa"), (["groups", 1, "name"], "base"),
            (["outliner", 0, "children", 0, "children"], ["onea", "missing"]),
            (["outliner", 0, "origin"], [1, 2, 3]), (["animations"], original["animations"] * 2),
            (["animations", 0, "animators"], {"unknown": dict(type="bone", keyframes=[])}),
            (["animations", 0, "animators", "arma", "type"], "effects"),
            (["animations", 0, "animators", "arma", "keyframes", 1, "time"], 0),
            (["animation_controllers"], [dict(name="custom")]),
        ]
        for index, (keys, replacement) in enumerate(cases):
            bad = copy.deepcopy(original)
            entry = bad
            for key in keys[:-1]:
                entry = entry[key]
            entry[keys[-1]] = replacement
            path = f"invalid_{index}.bbmodel"
            self.bb.call("model_save", model=bad, out=path)
            with self.subTest(path=keys), self.assertRaises(RuntimeError):
                self.compare(target=path)
        for args in (dict(texture="external.png", target_texture="external.png"),
                     dict(animations="a.json", target_animations="b.json"), dict(target="raw.geo.json")):
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.compare(**args)
