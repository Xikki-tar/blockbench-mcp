import base64
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

from blockbench import Blockbench, binary_path


def geometry(cubes):
    return {"minecraft:geometry": [{
        "description": {"texture_width": 16, "texture_height": 16, "identifier": "geometry.test"},
        "bones": [{"name": "root_bone", "cubes": cubes}]
    }]}


def exchange(root, requests):
    lines = [obj if isinstance(obj, str) else json.dumps(obj) for obj in requests]
    result = subprocess.run(
        [binary_path(), "--workspace", root, "--socket", str(Path(root) / "missing.sock")],
        text=True, input="\n".join(lines) + "\n", capture_output=True, check=True, timeout=15
    )
    return [json.loads(line) for line in result.stdout.splitlines()]


class ServerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)

    def test_protocol(self):
        packet = {"jsonrpc": "2.0", "id": "test", "method": "tools/list"}
        revision = "2026-07-28"
        meta = {"io.modelcontextprotocol/protocolVersion": revision,
                "io.modelcontextprotocol/clientInfo": {"name": "probe", "version": "0.1.0"},
                "io.modelcontextprotocol/clientCapabilities": {}}
        modern = {**packet, "params": {"_meta": meta}}
        answers = exchange(self.root, [
            "{", [], packet, {**modern, "method": "server/discover"}, modern,
            {**packet, "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01"}}},
            {**packet, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"}, packet,
            {**packet, "method": "tools/call", "params": {"name": "unknown"}},
            {**packet, "method": "ping"}
        ])
        self.assertEqual(len(answers), 10)
        self.assertEqual([x["error"]["code"] for x in answers[:3]], [-32700, -32600, -32002])
        self.assertIn(revision, answers[3]["result"]["supportedVersions"])
        self.assertEqual(answers[4]["result"]["resultType"], "complete")
        self.assertEqual(answers[5]["error"]["code"], -32022)
        self.assertEqual(answers[6]["result"]["protocolVersion"], "2025-06-18")
        tools = answers[7]["result"]["tools"]
        self.assertEqual(answers[4]["result"]["tools"], tools)
        self.assertEqual(len({t["name"] for t in tools}), 18)
        self.assertEqual(answers[8]["error"]["code"], -32602)
        self.assertEqual(answers[9]["result"], {})

    def test_store(self):
        model = {"elements": []}
        self.bb.call("model_save", out="test/a.json", model=model)
        with self.assertRaises(RuntimeError):
            self.bb.call("model_save", out="test/a.json", model={"elements": [{}]})
        self.assertEqual(self.bb.call("model_read", source="test/a.json")["model"], model)
        (self.root / "alias").symlink_to(self.root / "test")
        (self.root / "link.json").symlink_to(self.root / "test/a.json")
        for path in ("../escape.json", "/tmp/bb_mcp_escape.json", "alias/b.json", "unsafe.py", "link.json"):
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                self.bb.call("model_save", out=path, model=model)
        with self.assertRaises(RuntimeError):
            self.bb.call("model_read", source="link.json")
        self.assertFalse((self.root / "test/b.json").exists())
        self.assertFalse(self.bb.call("status")["connected"])

    def test_tesseract(self):
        sample = Path(__file__).resolve().parents[1] / "workspace/copper_orbit/native/model.geo.json"
        source = json.loads(sample.read_text())
        parts = source["minecraft:geometry"][0]["bones"][0]["cubes"]
        parts[0]["rotation"] = [0.0, 0.0, 0.0]
        result = self.bb.call("tesseract_rig", model=source, bone="outer", out="rig", period=12)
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
                self.bb.call("tesseract_rig", model=source, **{"out": "bad", **bad})
        parts[0]["rotation"][1] = 45
        with self.assertRaises(RuntimeError):
            self.bb.call("tesseract_rig", model=source, out="bad")
        parts.pop(0)
        with self.assertRaises(RuntimeError):
            self.bb.call("tesseract_rig", model=source, out="bad")
        self.assertFalse((self.root / "bad").exists())

    def test_glow(self):
        sample = Path(__file__).resolve().parents[1] / "workspace/copper_orbit/native"
        shutil.copytree(sample, self.root / "sample")
        base = self.bb.call("tesseract_rig", source="sample/model.geo.json", bone="outer",
                            texture="sample/texture.png", out="rig", period=12)
        clips = self.bb.call("model_read", source="rig/model.animation.json")["model"]
        clips["animations"]["rest"] = {"animation_length": 0.05, "bones": {}}
        self.bb.call("model_save", model=clips, out="clips.json")
        args = dict(source="rig/model.geo.json", animations="clips.json", animation="tesseract_rotate",
                    rest="rest", bone="outer", texture="rig/texture.png", radius=base["radius"],
                    pad_y=0.1, edges=True, sparks=6, out="luminous")
        info = self.bb.call("glow_rig", **args)
        self.assertIn("glow_rig", self.bb.call("status")["offline"])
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
                self.bb.call("glow_rig", **{**args, "out": "bad", **bad})
        self.assertFalse((self.root / "bad").exists())
        with self.assertRaisesRegex(RuntimeError, "sizes differ"):
            self.bb.open_project(texture="rig/texture.png", emission="small.png")
        with self.assertRaisesRegex(RuntimeError, "base texture"):
            self.bb.open_project(emission="small.png")
        minimal = self.bb.call("glow_rig", **{**args, "edges": False, "sparks": 0, "mask": "sample/texture.png",
                                               "out": "minimal"})
        self.assertEqual((minimal["edge_planes"], minimal["added_bones"]), (0, 2))

    def test_sequence(self):
        red = self.bb.call("texture", width=96, height=72, background="b11224", out="red.png")
        blue = self.bb.call("texture", width=96, height=72, background="283cea", out="blue.png")
        self.bb.call("texture", width=96, height=72, background="00000000", out="empty.png")
        self.bb.call("texture", width=80, height=50, out="small.png")
        frames = ["blue.png", "red.png", "blue.png", "red.png"]
        self.assertIn("encode_animation", self.bb.call("status")["offline"])
        for bad in [{"frames": []}, {"frames": ["red.png", "small.png"]}, {"frames": [None]},
                    {"frames": ["../red.png"]}, {"width": 0}, {"width": 97}, {"fps": 0}, {"fps": 51},
                    {"width": 65, "format": "mp4"}, {"background": "123456aa"}]:
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                self.bb.call("encode_animation", **{"frames": frames, "out": "bad", **bad})
        self.assertFalse((self.root / "bad").exists())
        if not shutil.which("ffmpeg"):
            self.skipTest("FFmpeg is required for movie encoding")
        full = self.bb.call("encode_animation", frames=frames, fps=25, out="full")
        self.assertEqual(full["png_base64"], blue["png_base64"])
        self.assertEqual(full["capture"]["duration"], 0.16)
        self.assertNotIn("frames", full["capture"]["settings"])
        movie = (self.root / "full/animation.gif").read_bytes()
        self.assertTrue(movie.startswith(b"GIF") and b"NETSCAPE2.0" in movie)
        with self.assertRaises(RuntimeError):
            self.bb.call("encode_animation", frames=["red.png"], out="full")
        self.assertEqual(movie, (self.root / "full/animation.gif").read_bytes())
        reduced = self.bb.call("encode_animation", frames=["empty.png", "blue.png"], width=64,
                               format="both", out="small", background="b11224", preview=False)
        self.assertEqual(reduced["capture"]["source_size"], [96, 72])
        self.assertEqual((reduced["capture"]["width"], reduced["capture"]["height"]), (64, 48))
        self.assertNotIn("png_base64", reduced)
        first = self.bb.call("texture", source="small/preview.png")["png_base64"]
        self.assertEqual(first, self.bb.call("texture", width=64, height=48, background="b11224")["png_base64"])
        self.assertEqual((self.root / "small/animation.mp4").read_bytes()[4:8], b"ftyp")
        self.assertEqual(red["png_base64"], self.bb.call("texture", source="red.png")["png_base64"])

    def test_layers(self):
        self.bb.call("texture", width=2, height=2, background="ef1041", out="base.png")
        self.bb.call("texture", width=1, height=1, background="00000100", out="hole.png")
        layers = [{"source": "base.png", "x": 1, "y": 0}, {"source": "hole.png", "x": 2, "y": 1}]
        edit = {"op": "pixel", "x": 1, "y": 0, "color": "fab125"}
        actual = self.bb.call("texture", width=3, height=2, layers=layers, operations=[edit])
        expected = self.bb.call("texture", width=3, height=2, operations=[
            {"op": "rect", "x": 1, "y": 0, "width": 2, "height": 2, "color": "ef1041"},
            {"op": "pixel", "x": 2, "y": 1, "color": "00000100"}, edit])
        self.assertEqual(actual["png_base64"], expected["png_base64"])
        for bad in [[], layers * 33, [{"source": "../base.png", "x": 0, "y": 0}],
                    [{"source": "base.png", "x": 2, "y": 0}], [{"source": "base.png", "x": 0}]]:
            with self.subTest(layers=bad), self.assertRaises(RuntimeError):
                self.bb.call("texture", width=3, height=2, layers=bad, out="bad.png")
        self.assertFalse((self.root / "bad.png").exists())

    def test_paint(self):
        result = self.bb.call("texture", width=4, height=2, out="tile.png", operations=[
            {"op": "fill", "color": "120000ff"},
            {"op": "rect", "x": 1, "y": 0, "width": 2, "height": 2, "color": "44ee66"},
            {"op": "pixel", "x": 0, "y": 1, "color": "ffffff00"},
            {"op": "line", "x": 3, "y": 1, "x2": 1, "y2": 1, "color": "123456"},
            {"op": "replace", "from": "44ee66", "color": "#deadbe"},
        ])
        tile = self.bb.call("texture", width=4, height=2, operations=[
            {"op": "stamp", "x": 0, "y": 0, "rows": ["abba", "cddd"],
             "palette": {"a": "120000", "b": "deadbe", "c": "ffffff00", "d": "123456"}}
        ])
        self.assertEqual(result["png_base64"], tile["png_base64"])
        self.assertEqual(base64.b64decode(result["png_base64"]), (self.root / "tile.png").read_bytes())
        self.assertNotIn("png_base64", self.bb.call("texture", source="tile.png", preview=False))
        with self.assertRaises(RuntimeError):
            self.bb.call("texture", source="tile.png", out="bad.png", operations=[
                {"op": "pixel", "x": 4, "y": 0, "color": "ff00ff"}
            ])
        self.assertFalse((self.root / "bad.png").exists())
        with self.assertRaises(RuntimeError):
            self.bb.call("texture", width=1, height=1, out="tile.png")

    def test_gecko(self):
        model = geometry([{"origin": [0, 0, 0], "size": [2, 1, 4], "uv": {
            "north": {"uv": [0, 0], "uv_size": [1, 2], "uv_rotation": 90},
            "south": {"uv": [2, 2], "uv_size": [-2, -1]},
            "east": {"uv": [1, 1], "uv_size": [1, 1]},
            "up": {"uv": [5, 6], "uv_size": [-2, -4]}
        }}])
        report = self.bb.call("uv_check", model=model)
        self.assertEqual((report["faces"], report["stretched"], report["worst_ratio"]), (4, 1, 4.0))
        self.assertTrue(report["issues"][0]["face"].endswith("/east"))
        self.bb.call("texture", width=16, height=16, background="abcdef", out="atlas.png")
        clips = {"animations": {"test": {"bones": {"root_bone": {}}}}}
        self.bb.call("model_save", model=clips, out="anim.json")
        packed = self.bb.call("uv_pack", model=model, texture="atlas.png", animations="anim.json",
                              density=1.5, padding=1, out="bundle")
        self.assertFalse(packed["checkerboard"])
        self.assertEqual(self.bb.call("model_read", source="bundle/model.animation.json")["model"], clips)
        check = self.bb.call("uv_check", source="bundle/model.geo.json", texture="bundle/texture.png")
        self.assertEqual(check["issues"], [])
        self.assertEqual(check["different_edges"], 0)
        self.assertGreater(check["checked_edges"], 0)
        with self.assertRaises(RuntimeError):
            self.bb.call("uv_pack", model=model, out="bundle")

    def test_box_and_java(self):
        box = geometry([{"origin": [0, 0, 0], "size": [2, 3, 4], "uv": [0, 0], "mirror": True}])
        report = self.bb.call("uv_pack", model=box, out="box", preview=False)
        self.assertEqual(report["report"]["faces"], 6)
        self.assertTrue(report["checkerboard"])
        self.assertEqual(report["report"]["stretched"], 0)
        java = {"elements": [{"from": [2, 3, 4], "to": [6, 5, 9], "faces": {
            "north": {"texture": "#0"}, "up": {"texture": "#0", "uv": [0, 4, 5, 0], "rotation": 270},
            "east": {"texture": "#0", "uv": [0, 0, 2, 0]},
            "south": {"texture": "#0", "uv": [13, 0, 17, 2]}
        }}]}
        report = self.bb.call("uv_check", model=java, limit=1)
        self.assertEqual((report["out_of_bounds"], report["degenerate"], report["stretched"]), (1, 1, 0))
        self.assertEqual(len(report["issues"]), 1)
        packed = self.bb.call("uv_pack", model=java, out="block", padding=0)
        self.assertEqual(packed["report"]["worst_ratio"], 1)
        self.assertIn("block/model.json", packed["files"])

    def test_edge(self):
        model = geometry([{"size": [1, 1, 1], "uv": {
            "north": {"uv": [0, 0], "uv_size": [1, 1]},
            "east": {"uv": [1, 0], "uv_size": [1, 1]}
        }}])
        self.bb.call("texture", width=16, height=16, out="diff.png", operations=[
            {"op": "pixel", "x": 0, "y": 0, "color": "00ff00"}
        ])
        report = self.bb.call("uv_check", model=model, texture="diff.png")
        self.assertEqual((report["checked_edges"], report["different_edges"]), (1, 1))
        self.assertEqual(report["issues"][0]["type"], "edge")
        untouched = self.bb.call("uv_pack", model=model, texture="diff.png", out="separate")
        self.assertEqual(untouched["report"]["different_edges"], 1)
        self.assertEqual(untouched["edge_pixels_changed"], 0)
        fixed = self.bb.call("uv_pack", model=model, texture="diff.png", out="matched", match_edges=True)
        self.assertEqual(fixed["report"]["different_edges"], 0)
        self.assertEqual(fixed["edge_pixels_changed"], 1)
        cube = geometry([{"size": [2, 1, 3], "uv": [0, 0]}])
        self.bb.call("texture", width=16, height=16, out="gradient.png", operations=[
            {"op": "pixel", "x": i % 16, "y": i // 16, "color": f"{i:02x}12a6"} for i in range(256)
        ])
        for scale in (0.25, 1, 2.5):
            out = "cube_" + str(scale)
            matched = self.bb.call("uv_pack", model=cube, texture="gradient.png", out=out,
                                   density=scale, match_edges=True)
            self.assertEqual(matched["report"]["checked_edges"], 12)
            self.assertEqual(matched["report"]["different_edges"], 0)
            self.assertGreater(matched["edge_pixels_changed"], 0)

    def test_converter(self):
        self.bb.call("texture", width=32, height=16, background="01020380", out="source.png",
                     operations=[{"op": "rect", "x": 16, "y": 0, "width": 16, "height": 16, "color": "a80000"}])
        if not self.bb.call("status")["converter"]:
            with self.assertRaisesRegex(RuntimeError, "converter"):
                self.bb.call("pixel_convert", source="source.png", sizes=[16], out="variants")
            return
        report = self.bb.call("pixel_convert", source="source.png", sizes=[16, 8], out="variants",
                              filter="nearest", colors=8, preserve_alpha=True)
        self.assertEqual([r["size"] for r in report["report"]["results"]], [[16, 8], [8, 4]])
        self.assertEqual(json.loads((self.root / "variants/report.json").read_text()), report["report"])
        expected = self.bb.call("texture", width=16, height=8, background="01020380",
                                operations=[{"op": "rect", "x": 8, "y": 0, "width": 8, "height": 8,
                                             "color": "a80000"}])
        self.assertEqual(report["png_base64"], expected["png_base64"])
        with self.assertRaises(RuntimeError):
            self.bb.call("pixel_convert", source="source.png", sizes=[0], out="invalid")
        with self.assertRaises(RuntimeError):
            self.bb.call("pixel_convert", source="source.png", sizes=[16], out="unsafe", script="x.py")
        self.assertFalse((self.root / "unsafe").exists())

    def test_invalid(self):
        bad = [
            {"minecraft:geometry": [0]},
            {"minecraft:geometry": [{"description": {"texture_width": 16, "texture_height": 16}, "bones": [0]}]},
            geometry(["broken"]), geometry([{}]), {"elements": [4]},
            {"elements": [{"from": [0, 0, 0], "to": [1, 1, 1], "faces": {
                "up": {"texture": "#a"}, "west": {"texture": "#b"}
            }}]}
        ]
        for model in bad:
            with self.subTest(model=model), self.assertRaises(RuntimeError):
                self.bb.call("uv_check", model=model)
        with self.assertRaises(RuntimeError):
            self.bb.call("texture", width=2049, height=1)
        with self.assertRaises(RuntimeError):
            self.bb.call("status", unknown=True)
        self.assertEqual(self.bb.request("ping", {}), {})


if __name__ == "__main__":
    unittest.main()
