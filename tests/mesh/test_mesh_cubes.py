import base64
import copy
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


def group_key(channel, time, xyz, mode="linear"):
    point = dict(zip("xyz", map(str, xyz), strict=True))
    return dict(channel=channel, time=time, interpolation=mode, data_points=[point])


class MeshCubeTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertIn("mesh_render", self.bb.call("status")["offline"])
        self.bb.call("texture", width=8, height=8, background="15b0ee", out="base.png", operations=[
            dict(op="rect", x=1, y=0, width=3, height=6, color="f51e11"),
            dict(op="rect", x=4, y=4, width=4, height=3, color="11ee44"),
        ])
        points = [[3, 0, 0], [4, 0, 0], [3, 1, 0], [3, 0, 1]]
        faces = [dict(indices=indices, uv=[[0, 0], [4, 0], [4, 8]])
                 for indices in ([0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3])]
        mesh = dict(name="tip", vertices=points, faces=faces, origin=[3, 0, 0])
        self.bb.call("mesh_build", name="sample", texture="base.png", meshes=[mesh], out="sample.bbmodel")
        self.project = self.bb.call("model_read", source="sample.bbmodel")["model"]
        atlas = self.project["textures"][0]
        atlas["uv_width"] = 4
        sides = {side: dict(texture=0, uv=[0, 0, 4, 8]) for side in
                 ("west", "east", "down", "up", "north", "south")}
        sides["south"] = dict(texture=atlas["uuid"], uv=[4, 0, 0, 8], rotation=90)
        self.cube = {"uuid": "block", "name": "block", "type": "cube", "origin": [1, 1, 1],
                     "from": [0, 0, 0], "to": [2, 2, 2], "faces": sides, "box_uv": False}
        self.project["elements"].append(self.cube)
        self.project["outliner"].append("block")
        self.view = dict(center=[1, 1, 1], span=3, size=64, lighting="faceted", yaw=0, pitch=0)

    def test_cube_topology(self):
        self.bb.call("model_save", model=self.project, out="mixed.bbmodel")
        report = self.bb.call("mesh_check", source="mixed.bbmodel")
        self.assertTrue(report["ok"] and report["closed"], report)
        self.assertEqual((report["meshes"], report["components"], report["vertices"]), (2, 2, 12))
        self.assertEqual((report["edges"], report["triangles"], report["quads"]), (18, 4, 6))
        self.assertAlmostEqual(report["signed_volume"], 8 + 1 / 6)
        exported = self.bb.call("mesh_export", source="mixed.bbmodel", out="obj")
        rows = (self.root / exported["obj"]).read_text().split("o block\n")[1].splitlines()
        normals = [list(map(float, s.split()[1:])) for s in rows if s.startswith("vn ")]
        self.assertEqual(normals, [[-1, 0, 0], [1, 0, 0], [0, -1, 0],
                                   [0, 1, 0], [0, 0, -1], [0, 0, 1]])
        uvs = [list(map(float, s.split()[1:])) for s in rows if s.startswith("vt ")]
        self.assertEqual(uvs[:20], [[0, 1], [0, 0], [1, 0], [1, 1]] * 5)
        self.assertEqual(uvs[20:], [[1, 0], [0, 0], [0, 1], [1, 1]])

    def test_cube_render(self):
        self.bb.call("model_save", model=self.project, out="mixed.bbmodel")
        front = dict(name="panel", vertices=[[0, 2, 2], [0, 0, 2], [2, 0, 2], [2, 2, 2]],
                     faces=[dict(indices=[0, 1, 2, 3], uv=[[8, 8], [0, 8], [0, 0], [8, 0]])])
        self.bb.call("mesh_build", name="front", texture="base.png", meshes=[front], out="front.bbmodel")
        view = dict(self.view, ambient=0, emission="base.png")
        still = self.bb.call("mesh_render", source="mixed.bbmodel", **view)
        expected = self.bb.call("mesh_render", source="front.bbmodel", **view)
        self.assertFalse(still["blank"])
        self.assertEqual(still["png_base64"], expected["png_base64"])
        sequence = self.bb.call("mesh_render", source="mixed.bbmodel", **view, format="frames",
                                camera_path=[dict(yaw=0), dict(yaw=90)], workers=2, out="frames")
        self.assertEqual(sequence["capture"]["meshes"], 2)
        self.assertEqual(sequence["capture"]["blank_frames"], [])
        first, second = [(self.root / f).read_bytes() for f in sequence["frames"]]
        self.assertEqual(first, base64.b64decode(still["png_base64"]))
        self.assertNotEqual(first, second)

    def test_cube_pose(self):
        self.cube.update(to=[2, 4, 6], origin=[1, 2, 3], rotation=[0, 0, 90], inflate=0.25)
        self.project["groups"] = [
            dict(uuid="outer", name="outer", origin=[0, 1, 0], rotation=[90, 0, 0]),
            dict(uuid="inner", name="inner", origin=[1, 0, 0], rotation=[0, 90, 0]),
        ]
        self.project["outliner"][1] = dict(uuid="outer", children=[dict(uuid="inner", children=["block"])])
        self.bb.call("model_save", model=self.project, out="pose.bbmodel")
        report = self.bb.call("mesh_check", source="pose.bbmodel")
        self.assertTrue(report["ok"], report)
        block = report["details"][1]
        self.assertAlmostEqual(block["signed_volume"], 2.5 * 4.5 * 6.5)
        for side, expected in (("min", [0.75, -1.25, -0.25]), ("max", [7.25, 3.25, 2.25])):
            for value, target in zip(block["bounds"][side], expected, strict=True):
                self.assertAlmostEqual(value, target)
        self.project["groups"][0]["visibility"] = False
        self.bb.call("model_save", model=self.project, out="hidden.bbmodel")
        hidden = self.bb.call("mesh_check", source="hidden.bbmodel")
        self.assertEqual((hidden["meshes"], hidden["faces"]), (1, 4))

    def test_disabled_faces(self):
        self.cube["faces"] = dict(south=self.cube["faces"]["south"], north=dict(texture=None))
        self.bb.call("model_save", model=self.project, out="partial.bbmodel")
        report = self.bb.call("mesh_check", source="partial.bbmodel")
        self.assertFalse(report["closed"])
        self.assertEqual((report["open_edges"], report["quads"], report["vertices"]), (4, 1, 8))
        self.assertEqual(report["details"][1]["bounds"], dict(min=[0, 0, 2], max=[2, 2, 2]))
        for yaw, blank in ((0, False), (180, True)):
            view = self.bb.call("mesh_render", source="partial.bbmodel", **dict(self.view, yaw=yaw))
            self.assertEqual(view["blank"], blank)
        self.cube["faces"]["south"]["texture"] = None
        self.bb.call("model_save", model=self.project, out="disabled.bbmodel")
        hidden = self.bb.call("mesh_check", source="disabled.bbmodel")
        self.assertTrue(hidden["ok"])
        self.assertEqual(hidden["meshes"], 1)
        self.project["elements"][0]["visibility"] = False
        self.bb.call("model_save", model=self.project, out="empty.bbmodel")
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_render", source="empty.bbmodel", **self.view)

    def test_invalid_cube(self):
        for i, patch in enumerate((
            dict(box_uv=True), dict(stretch=[0, 0, 1]), dict(rescale=True),
            dict(to=[-1, 2, 2]), dict(inflate=-2), dict(rotation=[0, 30]),
            dict(faces=dict(east=dict(texture=1, uv=[0, 0, 4, 8]))),
            dict(faces=dict(up=dict(texture=0))), dict(faces=dict(west=dict(uv=[0, 0, 4, 8]))),
            dict(faces=dict(south=dict(texture=0, uv=[0, 0, 4, 8], rotation=45))),
            dict(faces=dict(unknown=dict(texture=0, uv=[0, 0, 4, 8]))),
        )):
            project = copy.deepcopy(self.project)
            project["elements"][1].update(patch)
            source = f"invalid_{i}.bbmodel"
            self.bb.call("model_save", model=project, out=source)
            with self.subTest(patch=patch), self.assertRaises(RuntimeError):
                self.bb.call("mesh_render", source=source, **self.view, out="bad.png")
            self.assertFalse((self.root / "bad.png").exists())
        self.cube["faces"]["south"]["uv"][0] = 4.01
        self.bb.call("model_save", model=self.project, out="over.bbmodel")
        self.assertEqual(self.bb.call("mesh_check", source="over.bbmodel")["uv_out_of_bounds"], 1)
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_render", source="over.bbmodel", **self.view)

    def test_cube_budget(self):
        points = self.project["elements"][0]["vertices"]
        points.update({f"unused_{i}": [0, 0, 0] for i in range(65529 - len(points))})
        for i in range(2):
            source = f"large_{i}.bbmodel"
            self.bb.call("model_save", model=self.project, out=source)
            with self.assertRaisesRegex(RuntimeError, "vertex or face limit"):
                self.bb.call("mesh_check", source=source)
            self.project["elements"].reverse()

    def test_group_animation(self):
        fixed = copy.deepcopy(self.project)
        mesh, cube = fixed["elements"]
        mesh["origin"] = [0, 0, 0]
        mesh["vertices"] = {k: [3 - x, 2 - 2 * y, z] for k, (x, y, z) in mesh["vertices"].items()}
        cube.update({"from": [-1, 0, 0], "to": [3, 2, 2], "origin": [3, 0, 0], "rotation": [0, 0, 90]})
        self.bb.call("model_save", model=fixed, out="expected.bbmodel")
        self.project["groups"] = [
            dict(uuid="outer", name="axis", origin=[2, 0, 0], rotation=[0, 0, 30]),
            dict(uuid="inner", name="axis", origin=[3, 0, 0]),
        ]
        inner = dict(uuid="inner", children=[mesh["uuid"]])
        self.project["outliner"] = [dict(uuid="outer", children=[inner, "block"]), "disabled"]
        self.project["elements"].insert(0, dict(uuid="disabled", type="cube", faces=dict(up=dict(texture=None))))
        outer_track = [
            group_key("rotation", 0, [0, 0, 0]), group_key("rotation", 2, [0, 0, 120]),
            group_key("position", 0, [-1, 0, 0]), group_key("position", 2, [3, 0, 0]),
            group_key("scale", 0, [1, 1, 1]), group_key("scale", 2, [3, 1, 1]),
        ]
        inner_track = [group_key("rotation", 0, [0, 0, 90], "step"), group_key("rotation", 1.5, [0, 0, 180])]
        animators = dict(outer=dict(type="bone", keyframes=outer_track), inner=dict(type="bone", keyframes=inner_track))
        self.project["animations"] = [dict(name="other"), dict(name="spin", length=2, animators=animators)]
        self.bb.call("model_save", model=self.project, out="animated.bbmodel")
        view = dict(self.view, center=[2, -1, 0.75], yaw=13, pitch=15, span=9, size=96)
        expected = self.bb.call("mesh_render", source="expected.bbmodel", **view)
        moving = self.bb.call("mesh_render", source="animated.bbmodel", animation="spin", time=1, **view)
        rest = self.bb.call("mesh_render", source="animated.bbmodel", **view)
        self.assertFalse(moving["blank"])
        self.assertEqual(moving["png_base64"], expected["png_base64"])
        self.assertNotEqual(moving["png_base64"], rest["png_base64"])
        self.assertEqual(moving["clip_length"], 2)

    def test_mirrored_group(self):
        self.cube["faces"] = dict(south=self.cube["faces"]["south"])
        fixed = copy.deepcopy(self.project)
        fixed["elements"][1]["faces"]["south"]["uv"] = [4, 8, 0, 0]
        self.bb.call("model_save", model=fixed, out="expected.bbmodel")
        self.project["outliner"][1] = dict(uuid="pivot", name="pivot", origin=[1, 1, 1], children=["block"])
        track = dict(type="bone", keyframes=[group_key("scale", 0, [-1, 1, 1])])
        self.project["animations"] = [dict(name="flip", animators=dict(pivot=track))]
        self.bb.call("model_save", model=self.project, out="flip.bbmodel")
        image = self.bb.call("mesh_render", source="flip.bbmodel", animation="flip", **self.view)
        expected = self.bb.call("mesh_render", source="expected.bbmodel", **self.view)
        self.assertFalse(image["blank"])
        self.assertEqual(image["png_base64"], expected["png_base64"])

    def test_clip_selection(self):
        self.project["outliner"][1] = dict(uuid="pivot", name="pivot", children=["block"])
        key = group_key("position", 0, [1, 0, 0])
        track = dict(type="bone", keyframes=[key])
        clip = dict(name="move", animators=dict(pivot=track))
        for i, clips in enumerate((
            [], [dict(clip, name="unrelated")], [clip, clip], [dict(clip, animators=dict(unknown=track))],
            [dict(clip, animators=dict(pivot=dict(track, rotation_global=True)))],
            [dict(clip, animators=dict(pivot=dict(track, quaternion_interpolation=True)))],
            [dict(clip, animators=dict(pivot=dict(track, keyframes=[key, key])))],
            [dict(clip, animators=dict(pivot=dict(track, keyframes=[dict(key, interpolation="bezier")])))],
            [dict(clip, animators=dict(pivot=dict(track, keyframes=[group_key("scale", 0, ["x", 1, 1])])))],
            [dict(clip, animators=dict(pivot=dict(track, keyframes=[group_key("sound", 0, [1, 0, 0])])))],
        )):
            self.project["animations"] = clips
            source = f"clip_{i}.bbmodel"
            self.bb.call("model_save", model=self.project, out=source)
            self.assertTrue(self.bb.call("mesh_check", source=source)["ok"])
            with self.subTest(case=i), self.assertRaises(RuntimeError):
                self.bb.call("mesh_render", source=source, **self.view, animation="move", out="bad.png")
            self.assertFalse((self.root / "bad.png").exists())


if __name__ == "__main__":
    unittest.main()
