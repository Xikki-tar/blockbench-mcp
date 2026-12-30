import base64
import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class MeshTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        status = self.bb.call("status")
        self.assertFalse(status["connected"])
        self.assertFalse(status["auto_open"])
        self.assertTrue({"mesh_build", "mesh_check", "mesh_render", "mesh_export"}.issubset(status["offline"]))
        self.bb.call("texture", width=16, height=8, background="b55c3b", out="base.png", preview=False)
        self.bb.call("texture", width=16, height=8, background="140400", out="glow.png", preview=False)
        self.disk = dict(disk=[8, 4, 1])
        self.strip = [0, 0, 16, 8]

    def build(self, *meshes, out="model.bbmodel"):
        data = self.bb.call("mesh_build", meshes=meshes, name="sample", texture="base.png", out=out,
                            auto_open=False)
        self.assertNotIn("editor", data)
        self.assertEqual(data["meshes"], len(meshes))
        return data["file"]

    def tetra(self, offset=0):
        points = [[offset, 0, 0], [offset+1, 0, 0], [offset, 1, 0], [offset, 0, 1]]
        faces = [dict(indices=indices, uv=[[0, 0], [16, 0], [16, 8]])
                 for indices in ([0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3])]
        return dict(name="body", origin=[offset, 0, 0], vertices=points, faces=faces)

    def test_neoforge_block(self):
        source = self.build(self.tetra())
        args = dict(source=source, neoforge_block="my_mod:conduit", out="pack")
        data = self.bb.call("mesh_export", **args)
        self.assertEqual(data["identifier"], "my_mod:conduit")
        self.assertEqual(len(data["files"]), 6)
        self.assertIsNone(data["emission"])
        for path in data["files"]:
            self.assertTrue((self.root / path).is_file() and path.startswith("pack/assets/my_mod/"))
        obj = (self.root / data["obj"]).read_text().splitlines()
        self.assertEqual(obj[0], "mtllib conduit.mtl")
        self.assertIn("v 0.0625 0 0", obj)
        self.assertIn("vt 0 1", obj)
        self.assertIn("map_Kd my_mod:block/conduit", (self.root / data["mtl"]).read_text())
        model = json.loads((self.root / data["block"]).read_text())
        self.assertEqual(model["loader"], "neoforge:obj")
        self.assertEqual(model["model"], "my_mod:models/block/conduit.obj")
        self.assertTrue(model["flip_v"])
        self.assertEqual(json.loads((self.root / data["item"]).read_text())["parent"], "my_mod:block/conduit")
        state = json.loads((self.root / data["blockstate"]).read_text())
        self.assertEqual(state["variants"][""]["model"], "my_mod:block/conduit")
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_export", **args)
        for index, value in enumerate(("BAD:path", "mod:.", "mod:../bad", ":bad", "x:y:z", "x:", "no", 3)):
            folder = f"invalid_{index}"
            with self.subTest(value=value), self.assertRaises(RuntimeError):
                self.bb.call("mesh_export", out=folder, source=source, neoforge_block=value)
            self.assertFalse((self.root / folder).exists())
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_export", **dict(args, out="lit", emission="glow.png"))
        self.assertFalse((self.root / "lit").exists())

    def test_lathe_pipeline(self):
        center = [4, 2, -2]
        lathe = dict(center=center, segments=8, profile=[[0, -1], [3, -1], [3, 1], [0, 1]],
                     bands=[self.disk, self.strip, self.disk])
        source = self.build(dict(name="column", group="base", lathe=lathe, origin=center))
        doc = json.loads((self.root / source).read_text())
        faces = doc["elements"][0]["faces"].values()
        caps = [face for face in faces if len(face["vertices"]) == 3]
        self.assertEqual(len(caps), 16)
        self.assertTrue(all([8, 4] in face["uv"].values() for face in caps))
        (self.root / "base.png").unlink()
        report = self.bb.call("mesh_check", source=source)
        self.assertTrue(report["ok"] and report["closed"])
        self.assertEqual((report["vertices"], report["edges"], report["quads"]), (18, 40, 8))
        self.assertEqual(report["bounds"], dict(min=[1, 1, -5], max=[7, 3, 1]))
        self.assertAlmostEqual(report["signed_volume"], 72 * math.sin(math.pi / 4))
        view = dict(source=source, center=center, span=9, size=64, emission="glow.png", yaw=0, pitch=0)
        still = self.bb.call("mesh_render", **view, out="front.png")
        self.assertFalse(still["blank"])
        png = (self.root / still["file"]).read_bytes()
        self.assertEqual(png, base64.b64decode(still["png_base64"]))
        sequence = self.bb.call("mesh_render", **view, camera_path=[dict(pitch=0), dict(pitch=90)],
                                format="frames", workers=2, out="turn")
        self.assertEqual(sequence["capture"]["blank_frames"], [])
        self.assertEqual(sequence["capture"]["edge_frames"], [])
        first, second = [(self.root / f).read_bytes() for f in sequence["frames"]]
        self.assertEqual(png, first)
        self.assertNotEqual(first, second)
        exported = self.bb.call("mesh_export", source=source, emission="glow.png", out="export")
        self.assertEqual(exported["faces"], 24)
        self.assertEqual(len(exported["files"]), 4)
        material = (self.root / exported["mtl"]).read_text()
        self.assertIn("map_Kd texture.png", material)
        self.assertIn("map_Ke emission.png", material)
        self.assertTrue((self.root / exported["emission"]).is_file())

    def test_closed_profile(self):
        profile = [[1, 0], [3, 0], [3, 2], [1, 2], [1, 0]]
        lathe = dict(center=[0, 0, 0], segments=8, profile=profile,
                     bands=[self.disk, self.strip, self.disk, self.strip])
        source = self.build(dict(name="tube", lathe=lathe))
        report = self.bb.call("mesh_check", source=source)
        self.assertTrue(report["ok"] and report["closed"])
        self.assertEqual((report["components"], report["vertices"], report["faces"]), (1, 32, 32))
        self.assertAlmostEqual(report["signed_volume"], 64 * math.sin(math.pi / 4))

    def test_shape_tube(self):
        profile = [[1, 0], [3, 0], [3, 2], [1, 2], [1, 0]]
        lathe = dict(center=[3, 0, 3], segments=8, profile=profile,
                     bands=[self.disk, self.strip, self.disk, self.strip])
        source = self.build(dict(name="tube", lathe=lathe))
        options = dict(source=source, mesh=True, size=[1, 1, 1])
        for origin, count in (([2.5, 0.5, 2.5], 0), ([4, 0.5, 2.5], 8), ([4, 2, 2.5], 0)):
            self.assertEqual(self.bb.call("collision_shape", **options, origin=origin)["filled"], count)
        broken = self.tetra()
        broken["faces"].pop()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            self.bb.call("collision_shape", source=self.build(broken, out="open.bbmodel"), mesh=True)

    def test_indexed_export(self):
        source = self.build(self.tetra(), self.tetra(500000))
        report = self.bb.call("mesh_check", source=source)
        self.assertEqual((report["meshes"], report["components"], report["triangles"]), (2, 2, 8))
        for mesh in report["details"]:
            self.assertTrue(mesh["ok"] and mesh["closed"])
            self.assertAlmostEqual(mesh["signed_volume"], 1 / 6)
        package = self.bb.call("mesh_export", source=source, out="obj")
        self.assertEqual(package["files"], ["obj/model.obj", "obj/model.mtl", "obj/texture.png"])
        self.assertIsNone(package["emission"])
        path = self.root / package["obj"]
        rows = path.read_text().splitlines()
        self.assertEqual(rows[0], "mtllib model.mtl")
        self.assertEqual(len({r for r in rows if r.startswith("o ")}), 2)
        vertices = [list(map(float, s.split()[1:])) for s in rows if s.startswith("v ")]
        self.assertEqual(vertices[4], [500000, 0, 0])
        uvs = [list(map(float, s.split()[1:])) for s in rows if s.startswith("vt ")]
        self.assertEqual(uvs[:3], [[0, 1], [1, 1], [1, 0]])
        normals = [list(map(float, s.split()[1:])) for s in rows if s.startswith("vn ")]
        self.assertEqual(normals[0], [0, 0, -1])
        self.assertTrue(all(math.isclose(math.hypot(*n), 1) for n in normals))
        faces = [s for s in rows if s.startswith("f ")]
        self.assertEqual(faces[4], "f 5/13/5 7/14/5 6/15/5")
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_export", source=source, out="obj")
        self.assertEqual(path.read_text().splitlines(), rows)

    def test_edge_diagnostics(self):
        for kind, field in [("open", "open_edges"), ("flipped", "inconsistent_edges"),
                            ("triple", "non_manifold_edges")]:
            with self.subTest(kind=kind):
                mesh = self.tetra()
                if kind == "open":
                    mesh["faces"].pop()
                elif kind == "flipped":
                    mesh["faces"][0]["indices"].reverse()
                else:
                    mesh["faces"].append(mesh["faces"][0])
                source = self.build(mesh, out=kind + ".bbmodel")
                report = self.bb.call("mesh_check", source=source, limit=1)
                self.assertFalse(report["ok"])
                self.assertEqual(report["closed"], kind == "flipped")
                self.assertEqual(report[field], 3)
                self.assertEqual(report["issue_count"], 3)
                self.assertTrue(report["truncated"])
                self.assertEqual(len(report["issues"]), 1)

    def test_inverted_component(self):
        mesh = self.tetra()
        other = self.tetra(7)
        mesh["vertices"].extend(other["vertices"])
        for face in other["faces"]:
            face["indices"] = [4 + i for i in reversed(face["indices"])]
            mesh["faces"].append(face)
        report = self.bb.call("mesh_check", source=self.build(mesh))
        self.assertTrue(report["closed"])
        self.assertFalse(report["ok"])
        self.assertEqual((report["components"], report["inverted_components"]), (2, 1))
        self.assertAlmostEqual(report["signed_volume"], 0)
        self.assertAlmostEqual(report["issues"][0]["signed_volume"], -1 / 6)

    def test_broken_external_model(self):
        source = self.build(self.tetra())
        path = self.root / source
        doc = json.loads(path.read_text())
        mesh = doc["elements"][0]
        first, second, *_ = mesh["faces"].values()
        first["uv"] = dict.fromkeys(first["vertices"], [2, 2])
        second["uv"][second["vertices"][0]] = [-1, 9]
        a, b, _ = first["vertices"]
        mesh["vertices"][a] = mesh["vertices"][b]
        path.write_text(json.dumps(doc))
        report = self.bb.call("mesh_check", source=source)
        self.assertEqual(report["degenerate_faces"], 2)
        self.assertEqual((report["degenerate_uv"], report["uv_out_of_bounds"]), (1, 1))
        self.assertFalse(report["ok"])
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_export", source=source, out="broken")
        self.assertFalse((self.root / "broken").exists())

    def test_rejected_inputs(self):
        mesh = self.tetra()
        mesh["faces"][0]["indices"][0] = 9
        with self.assertRaises(RuntimeError):
            self.build(mesh)
        lathe = dict(center=[0, 0, 0], segments=8, profile=[[2, 0], [2, 1]], bands=[self.disk])
        with self.assertRaises(RuntimeError):
            self.build(dict(name="bad", lathe=lathe))
        source = self.build(self.tetra())
        self.bb.call("texture", width=8, height=8, background="010203", out="small.png", preview=False)
        for settings in (dict(limit=0), dict(limit=101), dict(emission="small.png")):
            with self.assertRaises(RuntimeError):
                self.bb.call("mesh_check", source=source, **settings)
        with self.assertRaises(RuntimeError):
            self.bb.call("mesh_render", source=source, out="frames", format="frames",
                         camera_path=[dict(span=0)])
        self.assertFalse((self.root / "frames").exists())


if __name__ == "__main__":
    unittest.main()
