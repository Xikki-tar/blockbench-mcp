import base64
import json
import shutil
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from scripts.blockbench import ROOT
from scripts.effects.geodesic_shell import geodesic_shell
from scripts.effects.glow import glow
from scripts.effects.tesseract import tesseract
from tests.server_case import ServerCase


class EffectTests(ServerCase):
    def test_geodesic_shell(self):
        import math

        for detail, glass, count in [(0, 0, 20), (1, 0.12, 80)]:
            path = f"shell_{detail}"
            result = geodesic_shell(self.bb, radius=24, detail=detail, glass=glass,
                                  center=[7, 37, -2], color="9463e5", accent="ace1ff", out=path)
            self.assertNotIn("geodesic_shell", self.bb.call("status")["offline"])
            self.assertEqual(result["triangles"], count)
            self.assertEqual(result["struts"], 3 * count // 2)
            self.assertEqual(result["nodes"] - result["struts"] + count, 2)
            self.assertEqual(len(result["files"]), 4)
            for name in result["files"]:
                self.assertTrue((self.root / name).is_file())
            shell = self.bb.call("model_read", source=result["files"][0])["model"]
            root, frame, nodes, panels = shell["minecraft:geometry"][0]["bones"]
            self.assertEqual(len(panels["cubes"]), count if glass else 0)
            self.assertEqual(len(nodes["cubes"]), result["nodes"])
            self.assertEqual(root["pivot"], [7, 37, -2])
            joints = [part["pivot"] for part in nodes["cubes"]]
            for joint in joints:
                self.assertAlmostEqual(math.dist(joint, root["pivot"]), 24)
            contacts = []
            for edge in frame["cubes"]:
                _, pitch, yaw = map(math.radians, edge["rotation"])
                axis = [-math.cos(yaw)*math.cos(pitch), math.sin(yaw)*math.cos(pitch), math.sin(pitch)]
                ends = []
                for sign in (-0.5, 0.5):
                    point = [a + sign * b * edge["size"][0] for a, b in zip(edge["pivot"], axis)]
                    distances = [math.dist(joint, point) for joint in joints]
                    self.assertLess(min(distances), 1e-6)
                    ends.append(distances.index(min(distances)))
                contacts.append(tuple(sorted(ends)))
            self.assertEqual(len(set(contacts)), result["struts"])
            for key in ("report", "emission_report"):
                for field in ("out_of_bounds", "stretched", "different_edges", "degenerate"):
                    self.assertEqual(result[key][field], 0)
            with self.assertRaises(RuntimeError):
                geodesic_shell(self.bb, radius=16, out=path)
        for bad in ({"radius": 0}, {"detail": 2}, {"glass": -0.5}, {"strut": 4},
                    {"center": [1, 2]}, {"color": "aabbcc00"}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                geodesic_shell(self.bb, **{"radius": 16, "out": "bad_shell", **bad})
            self.assertFalse((self.root / "bad_shell").exists())

    def test_shield_frame_color(self):
        self.assertNotIn("geodesic_shell", self.bb.call("status")["offline"])
        args = dict(radius=23.75, detail=1, strut=0.36, center=[0, 76, 0], glass=0.052,
                    color="9478dc", accent="acdeff", spin_period=30.72, spin_tilt=27,
                    contact_angle=36, contact_color="8231ed", auto_open=False)
        legacy = {
            "base.png": ("4a3c6e", "6b8a9e", "a2d1f0"),
            "emission.png": ("151120", "3c4d59", "5b7586"),
            "texture.png": ("5f4d8e", "a7d7f7", "fdffff"),
        }
        for folder, color in (("original", None), ("black", "000000"), ("tinted", "#305784")):
            options = {} if color is None else {"frame_color": color}
            geodesic_shell(self.bb, **args, **options, out=folder)
            if color is not None:
                for name in ("model.geo.json", "model.animation.json"):
                    self.assertEqual((self.root / folder / name).read_bytes(),
                                     (self.root / "original" / name).read_bytes())
            for name, palette in legacy.items():
                with self.subTest(folder=folder, name=name):
                    if color is not None:
                        palette = ("00000000" if name == "emission.png" else color,) * 3
                    operations = [
                        dict(op="rect", x=0, y=47, width=14, height=14, color=palette[0]),
                        dict(op="rect", x=16, y=47, width=14, height=14, color=palette[1]),
                        dict(op="rect", x=21, y=52, width=4, height=4, color=palette[2]),
                    ]
                    expected = self.bb.call("texture", source=f"original/{name}", operations=operations)
                    self.assertEqual((self.root / folder / name).read_bytes(),
                                     base64.b64decode(expected["png_base64"]))
        for bad in ("", "fff", "gg0000", "00000000", "#12345680", 0, False, None, [], {}):
            with self.subTest(frame_color=bad), self.assertRaises(RuntimeError):
                geodesic_shell(self.bb, **args, frame_color=bad, out="invalid_frame")
            self.assertFalse((self.root / "invalid_frame").exists())

    def test_shield_spin(self):
        import math

        args = dict(radius=23.75, center=[3, 76, -9], detail=1)
        plain = geodesic_shell(self.bb, **args, out="plain")
        spin = geodesic_shell(self.bb, **args, spin_period=7.68, out="spin")
        self.assertEqual(len(spin["files"]), 5)
        for path in plain["files"]:
            self.assertEqual((self.root / path).read_bytes(), (self.root / "spin" / Path(path).name).read_bytes())
        normal = self.bb.call("model_read", source="plain/model.geo.json")["model"]["minecraft:geometry"][0]
        for angle in (5, 36, 60):
            folder = f"contact_{angle}"
            options = {"spin_period": 7.68, "contact_color": "8231ed"} if angle == 36 else {}
            result = geodesic_shell(self.bb, **args, contact_angle=angle, out=folder, **options)
            self.assertEqual(len(result["files"]), 5 if options else 4)
            geo = self.bb.call("model_read", source=f"{folder}/model.geo.json")["model"]["minecraft:geometry"][0]
            self.assertEqual(geo["bones"][:-1], normal["bones"])
            patch = geo["bones"][-1]
            self.assertEqual(patch["name"], "shield_contact")
            self.assertNotIn("parent", patch)
            self.assertEqual(patch["pivot"], [3, 76, 14.75])
            self.assertEqual(len(patch["cubes"]), 70)
            rings = [part for part in patch["cubes"] if part["name"].startswith("mantle_ring_")]
            self.assertEqual(len(rings), 14)
            edge = 2 * args["radius"] * math.sin(math.radians(angle))
            for ring in rings:
                self.assertAlmostEqual(ring["size"][0], edge)
                self.assertAlmostEqual(ring["size"][1], edge)
                self.assertGreater(ring["size"][2], 0)
                self.assertGreaterEqual(ring["uv"]["north"]["uv"][1], 64)
            heights = [ring["origin"][2] + ring["size"][2] for ring in rings]
            self.assertGreater(heights[0], patch["pivot"][2])
            self.assertGreater(heights[0], heights[-1])
            self.assertLessEqual(max(heights) + 9, geo["description"]["visible_bounds_width"] * 8)
            self.assertTrue(all(b <= a + 1e-8 for a, b in zip(heights, heights[1:])))
            for report in ("report", "emission_report"):
                for field in ("out_of_bounds", "stretched", "different_edges", "degenerate"):
                    self.assertEqual(result[report][field], 0)
        for source in ("spin/model.animation.json", "contact_36/model.animation.json"):
            clip = self.bb.call("model_read", source=source)["model"]["animations"]["shield_spin"]
            self.assertTrue(clip["loop"])
            self.assertEqual(clip["animation_length"], 7.68)
            self.assertEqual(list(clip["bones"]), ["shield"])
            keys = clip["bones"]["shield"]["rotation"]
            self.assertEqual(len(keys), 9)
            for step, (t, key) in enumerate(sorted(keys.items(), key=lambda item: float(item[0]))):
                self.assertAlmostEqual(float(t), step * 0.96)
                self.assertEqual(key["vector"], [0, -45 * step, 0])
        for bad in ({"spin_period": 0}, {"spin_period": 601}, {"contact_angle": 4.9}, {"contact_angle": 61},
                    {"contact_color": "8231ed"}, {"contact_angle": 25, "contact_color": "8321ed01"}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                geodesic_shell(self.bb, **args, **bad, out="bad_spin")
            self.assertFalse((self.root / "bad_spin").exists())

    def test_shield_axis(self):
        opts = dict(radius=23.75, center=[0, 76, 0], spin_period=15.36, contact_angle=36)
        geodesic_shell(self.bb, **opts, spin_tilt=27, out="gyro")
        geo = self.bb.call("model_read", source="gyro/model.geo.json")["model"]["minecraft:geometry"][0]
        parts = {bone["name"]: bone for bone in geo["bones"]}
        self.assertEqual(parts["shield"]["pivot"], parts["shield_rotor"]["pivot"])
        self.assertEqual(parts["shield_rotor"]["parent"], "shield")
        self.assertNotIn("parent", parts["shield_contact"])
        for name in ("shield_nodes", "shield_glass", "shield_edges"):
            self.assertEqual(parts[name]["parent"], "shield_rotor")
        path = "gyro/model.animation.json"
        report = self.bb.call("animation_check", source=path, animation="shield_spin")
        self.assertTrue(report["ok"], report)
        clip = self.bb.call("model_read", source=path)["model"]["animations"]["shield_spin"]
        tracks = clip["bones"]
        self.assertEqual(set(tracks), {"shield", "shield_rotor"})
        values = {float(t): k["vector"] for t, k in tracks["shield"]["rotation"].items()}
        self.assertEqual(len(values), 129)
        self.assertEqual(values[0], values[15.36])
        self.assertEqual(values[3.84], [-27, 0, 0])
        self.assertEqual(values[11.52], [27, 0, 0])
        self.assertEqual(values[1.92][2], 18)
        self.assertEqual(values[5.76][2], -18)
        yaw = tracks["shield_rotor"]["rotation"]
        self.assertEqual(yaw["15.36000000"]["vector"], [0, -360, 0])
        for bad in ({"spin_tilt": 1}, {"spin_tilt": -1, "spin_period": 1},
                    {"spin_tilt": 61, "spin_period": 1}):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                geodesic_shell(self.bb, **bad, radius=8, out="bad_tilt")
            self.assertFalse((self.root / "bad_tilt").exists())

    def test_tesseract(self):
        sample = ROOT / "workspace/copper_orbit/native/model.geo.json"
        source = json.loads(sample.read_text())
        parts = source["minecraft:geometry"][0]["bones"][0]["cubes"]
        parts[0]["rotation"] = [0.0, 0.0, 0.0]
        result = tesseract(self.bb, model=source, bone="outer", out="rig", period=12)
        self.assertEqual(result["report"]["stretched"], 0)
        self.assertEqual(result["report"]["out_of_bounds"], 0)
        model = self.bb.call("model_read", source="rig/model.geo.json")["model"]
        bones = model["minecraft:geometry"][0]["bones"]
        self.assertEqual(len(bones), 26)
        self.assertEqual(sum(len(b.get("cubes", [])) for b in bones), 48)
        data = self.bb.call("model_read", source="rig/model.animation.json")["model"]
        clip = data["animations"]["tesseract_rotate"]
        self.assertTrue(clip["loop"])
        self.assertEqual(clip["animation_length"], 12)
        turn = clip["bones"]["hyper_turn"]["rotation"]
        self.assertEqual([k["vector"][0] for k in turn.values()], [0, 90, 180, 270, 360])
        for name, channels in clip["bones"].items():
            for kind, keys in channels.items():
                times = list(map(float, keys))
                self.assertEqual(times, sorted(times))
                self.assertEqual((times[0], times[-1]), (0, 12))
                values = [k["vector"] for k in keys.values()]
                if kind == "rotation":
                    axis = 0 if name == "hyper_turn" else 2
                    self.assertAlmostEqual(values[-1][axis] - values[0][axis], 360)
                    self.assertLess(max(abs(a[axis] - b[axis]) for a, b in zip(values, values[1:])), 180)
                else:
                    self.assertEqual(values[0], values[-1])
                    if kind == "scale":
                        self.assertTrue(all(x == y == z and x > 0 for x, y, z in values))
        for bad in [{"steps": 37}, {"period": 0.01}, {"depth": 1.5}, {"bone": "absent"},
                    {"source": "other.json"}, {"out": "rig"}]:
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                tesseract(self.bb, model=source, **{"out": "bad", **bad})
        parts[0]["rotation"][1] = 45
        with self.assertRaises(RuntimeError):
            tesseract(self.bb, model=source, out="bad")
        parts.pop(0)
        with self.assertRaises(RuntimeError):
            tesseract(self.bb, model=source, out="bad")
        self.assertFalse((self.root / "bad").exists())

    def test_breaks(self):
        sample = ROOT / "workspace/copper_orbit/native"
        shutil.copytree(sample, self.root / "sample")
        args = dict(source="sample/model.geo.json", bone="outer", texture="sample/texture.png", steps=96)
        phases = [step * 3.75 for step in range(97)]
        phases[20] = phases[19] - 1
        cuts = [dict(edge=i, start=0.25, end=0.75, cap=[25, 1, 4], bridge=[25, 1, 1])
                for i in range(32)]
        info = tesseract(self.bb, **args, out="broken", breaks=cuts, phase_degrees=phases)
        self.assertEqual((info["breaks"], info["bridges"]), (32, 32))
        for key in ("stretched", "different_edges", "out_of_bounds", "degenerate"):
            self.assertEqual(info["report"][key], 0, info["report"])
        model = self.bb.call("model_read", source=info["files"][0])["model"]
        clips = self.bb.call("model_read", source=info["files"][1])["model"]["animations"]
        tracks = clips["tesseract_rotate"]["bones"]
        self.assertEqual([item["vector"][0] for item in tracks["hyper_turn"]["rotation"].values()], phases)
        bones = {b["name"]: b for b in model["minecraft:geometry"][0]["bones"]}
        self.assertEqual(len(bones), 58)
        for index in range(32):
            name = f"hyper_contact_{index}"
            beam = bones[name]
            self.assertIn(beam["parent"], bones)
            lengths = beam["cubes"][0]["size"]
            axis = lengths.index(max(lengths))
            scale = [item["vector"] for item in tracks[name]["scale"].values()]
            self.assertEqual(scale[0], scale[-1])
            self.assertTrue(all(v[axis] == 1 for v in scale))
            self.assertLess(min(min(v) for v in scale), 0.02)
        for bad in [{"phase_degrees": phases[1:]}, {"phase_degrees": [0] * 96 + [360]},
                    {"breaks": [cuts[0]] * 2}, {"breaks": [dict(cuts[0], edge=32)]},
                    {"breaks": [dict(cuts[0], start=0.74)]}, {"breaks": [dict(cuts[0], cap=[999, 2, 1])]},
                    {"breaks": [dict(cuts[0], bridge=[1, 2, 0])]}]:
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                tesseract(self.bb, **args, out="bad", **bad)
        self.assertFalse((self.root / "bad").exists())

    def test_glow(self):
        sample = ROOT / "workspace/copper_orbit/native"
        shutil.copytree(sample, self.root / "sample")
        base = tesseract(self.bb, source="sample/model.geo.json", bone="outer",
                            texture="sample/texture.png", out="rig", period=12)
        clips = self.bb.call("model_read", source="rig/model.animation.json")["model"]
        clips["animations"]["rest"] = {"animation_length": 0.05, "bones": {}}
        self.bb.call("model_save", model=clips, out="clips.json")
        args = dict(source="rig/model.geo.json", animations="clips.json", animation="tesseract_rotate",
                    rest="rest", bone="outer", texture="rig/texture.png", radius=base["radius"],
                    pad_y=0.1, edges=True, sparks=6, out="luminous")
        info = glow(self.bb, **args)
        self.assertNotIn("glow_rig", self.bb.call("status")["offline"])
        self.assertEqual((info["edge_planes"], info["added_bones"], info["period"]), (112, 17, 12))
        for atlas in ("base", "emission", "texture"):
            result = self.bb.call("uv_check", source="luminous/model.geo.json", texture=f"luminous/{atlas}.png")
            self.assertEqual(result["texture_size"], [128, 128])
            self.assertGreater(result["checked_edges"], 0)
            self.assertFalse(any(result[k] for k in ("out_of_bounds", "stretched", "degenerate")))
            if atlas != "texture":
                self.assertEqual(result, info["report" if atlas == "base" else "emission_report"])
        original = self.bb.call("model_read", source=args["source"])["model"]["minecraft:geometry"][0]
        lit = self.bb.call("model_read", source="luminous/model.geo.json")["model"]["minecraft:geometry"][0]
        bones = {b["name"]: b for b in lit["bones"]}
        for b in original["bones"]:
            cubes = b.get("cubes", [])
            self.assertEqual(cubes, bones[b["name"]].get("cubes", [])[:len(cubes)])
        self.assertEqual(bones["glow_heart"]["parent"], "outer")
        self.assertNotIn("parent", bones["glow_pad"])
        motion = self.bb.call("model_read", source="luminous/model.animation.json")["model"]["animations"]
        idle = motion["rest"]["bones"]
        self.assertEqual(len(idle), 17)
        self.assertEqual(idle["glow_outer_0_0"]["scale"]["0.0"]["vector"], [0.001] * 3)
        for name, channels in motion["tesseract_rotate"]["bones"].items():
            if name not in idle:
                self.assertEqual(channels, clips["animations"]["tesseract_rotate"]["bones"][name])
                continue
            for kind, keys in channels.items():
                times = list(map(float, keys))
                self.assertEqual((times[0], times[-1]), (0, 12))
                self.assertEqual(times, sorted(times))
                values = [k["vector"] for k in keys.values()]
                for a, b in zip(values[0], values[-1]):
                    self.assertAlmostEqual((a - b) % 360 if kind == "rotation" else a - b, 0)
        self.bb.call("texture", width=16, height=16, out="small.png", preview=False)
        for bad in [{"radius": 0}, {"sparks": 17}, {"bone": "absent"}, {"rest": "tesseract_rotate"},
                    {"mask": "small.png"}, {"source": "luminous/model.geo.json", "texture": "luminous/base.png"},
                    {"gain": 4}, {"color": "aabbcc00"}, {"out": "luminous"}]:
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                glow(self.bb, **{**args, "out": "bad", **bad})
        self.assertFalse((self.root / "bad").exists())
        with self.assertRaisesRegex(RuntimeError, "sizes differ"):
            self.bb.open_project(texture="rig/texture.png", emission="small.png")
        with self.assertRaisesRegex(RuntimeError, "base texture"):
            self.bb.open_project(emission="small.png")
        minimal = glow(self.bb, **{**args, "edges": False, "sparks": 0, "mask": "sample/texture.png",
                                               "out": "minimal"})
        self.assertEqual((minimal["edge_planes"], minimal["added_bones"]), (0, 2))


if __name__ == "__main__":
    unittest.main()
