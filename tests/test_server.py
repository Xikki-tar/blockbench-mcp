import base64
import json
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from scripts.blockbench import Blockbench, binary_path
from tests.server_case import ServerCase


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


class ServerTests(ServerCase):
    def test_closed_output(self):
        reader, writer = os.pipe()
        os.close(reader)
        with os.fdopen(writer, "wb") as stream:
            for args in (["tools"], ["--version"], ["--help"], ["call", "status", "{}"]):
                with self.subTest(args=args):
                    result = subprocess.run([binary_path(), "--workspace", self.root, "--socket",
                                             self.root / "missing.sock", *args],
                                            stdout=stream, stderr=subprocess.PIPE, timeout=10)
                    self.assertEqual((result.returncode, result.stderr), (0, b""))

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
        self.assertEqual(len({t["name"] for t in tools}), 39)
        removed = {"tesseract_rig", "glow_rig", "geodesic_shell"}
        self.assertTrue(removed.isdisjoint(t["name"] for t in tools))
        self.assertTrue(removed.isdisjoint(self.bb.call("status")["offline"]))
        for name in removed:
            with self.assertRaisesRegex(RuntimeError, "Unknown tool"):
                self.bb.call(name)
        catalog = {tool["name"]: tool for tool in tools}
        for name in ("uv_pick", "texture_audit", "model_diff", "collision_check", "collision_shape", "motion_check", "mesh_check"):
            self.assertTrue(catalog[name]["annotations"]["readOnlyHint"])
        for name in ("model_snapshot", "render_offline", "mesh_build", "mesh_export", "mesh_render"):
            self.assertFalse(catalog[name]["annotations"]["readOnlyHint"])
        self.assertEqual(catalog["uv_pick"]["inputSchema"]["required"], ["source", "x", "y"])
        self.assertEqual(catalog["render_offline"]["inputSchema"]["properties"]["times"]["maxItems"], 1920)
        self.assertEqual(catalog["uv_preview"]["inputSchema"]["required"], ["source", "texture", "bone"])
        self.assertTrue(catalog["animation_check"]["annotations"]["readOnlyHint"])
        self.assertFalse(catalog["animation_reduce"]["annotations"]["readOnlyHint"])
        self.assertFalse(catalog["animation_sync"]["annotations"]["readOnlyHint"])
        self.assertTrue(catalog["model_check"]["annotations"]["readOnlyHint"])
        self.assertTrue(catalog["pose_probe"]["annotations"]["readOnlyHint"])
        self.assertFalse(catalog["render_frames"]["annotations"]["readOnlyHint"])
        self.assertFalse(catalog["project_copy"]["annotations"]["readOnlyHint"])
        self.assertEqual(catalog["encode_animation"]["inputSchema"]["properties"]["frames"]["maxItems"], 1920)
        for field in ("times", "camera_path"):
            self.assertEqual(catalog["render_frames"]["inputSchema"]["properties"][field]["maxItems"], 1920)
        self.assertTrue(catalog["plugin_list"]["annotations"]["readOnlyHint"])
        self.assertTrue(catalog["plugin_info"]["annotations"]["openWorldHint"])
        self.assertFalse(catalog["plugin_download"]["annotations"]["destructiveHint"])
        self.assertEqual(answers[8]["error"]["code"], -32602)
        self.assertEqual(answers[9]["result"], {})

    def test_probe_validation(self):
        opts = dict(project="probe", revision=2, animation="rotate", times=[0, 1],
                    points=[dict(target="joint"), dict(position=[0, 8, 0])])
        for update, failure in [
            (dict(times=[-0.1]), "times in seconds"),
            (dict(times=[1000.001]), "editor timeline"),
            (dict(times=[]), "point samples"),
            (dict(points=[dict(target="joint", offset=[0, 0, 1])]), "offsets"),
            (dict(points=[dict(position=[0, 8, 0])]), "must have a target"),
            (dict(points=[dict(target="joint", position=[0, 8, 0])]), "only accept"),
            (dict(points=[dict(target="joint", offset=[1])]), "offset XYZ"),
            (dict(pairs=[dict(a=0, b=2)]), "Point index"),
            (dict(pairs=[dict(a=0, b=1, tolerance=-1)]), "nonnegative"),
            (dict(pairs=[dict(a=0, b=1, gap=4)]), "Unknown pair"),
            (dict(samples=False), "Supply pairs"),
            (dict(overlays=[1]), "named overlays"),
            (dict(overlays=["pulse"]*9), "named overlays"),
            (dict(times=[0]*960, points=[dict(target="joint")]*128), "point samples"),
        ]:
            with self.subTest(failure=failure), self.assertRaisesRegex(RuntimeError, failure):
                self.bb.call("pose_probe", **{**opts, **update})
        with self.assertRaisesRegex(RuntimeError, "editor timeline"):
            self.bb.call("playback", project="probe", mode="seek", time=1200)

    def test_compact_json(self):
        nested = [0] * 240000
        for _ in range(75):
            nested = [nested]
        model = dict(elements=[], payload=nested)
        self.bb.call("model_save", out="deep.json", model=model)
        data = (self.root / "deep.json").read_bytes()
        self.assertLess(len(data), 500000)
        self.assertTrue(data.endswith(b"\n"))
        self.assertEqual(json.loads(data), model)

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

    def test_java_parent(self):
        base = "src/main/resources/assets"
        root = f"{base}/base/models/block/frame.json"
        child = f"{base}/test/models/block/blue.json"
        item = f"{base}/test/models/item/blue.json"
        frame = {"textures": {"0": "base:block/a", "particle": "#0"},
                 "display": {"ground": {"scale": [1, 1, 1]}},
                 "elements": [{"from": [0, 0, 0], "to": [16, 16, 16],
                               "faces": {"north": {"texture": "#0", "uv": [0, 0, 16, 16]}}}]}
        blue = {"parent": "base:block/frame", "textures": {"0": "test:block/b"}}
        icon = {"parent": "test:block/blue", "display": {"gui": {"scale": [0.5, 0.5, 0.5]}}}
        for path, model in [(root, frame), (child, blue), (item, icon)]:
            self.assertEqual(self.bb.call("model_save", model=model, out=path)["format"], "java")
        resolved = self.bb.call("model_read", source=item, resolve_parent=True)["model"]
        self.assertEqual(resolved["elements"], frame["elements"])
        self.assertEqual(resolved["textures"], {"0": "test:block/b", "particle": "#0"})
        self.assertEqual(resolved["display"], {**frame["display"], **icon["display"]})
        self.assertNotIn("parent", resolved)
        self.assertEqual(self.bb.call("uv_check", source=item), self.bb.call("uv_check", source=root))
        self.assertEqual(self.bb.call("model_read", source=child)["model"], blue)
        self.assertEqual(self.bb.call("model_read", source=item)["model"], icon)
        for bad in ("../base:block/frame", "test:../foo", "test:/tmp/mesh", "test:x:y", "a//b"):
            with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                self.bb.call("model_save", out="bad.json", model={"parent": bad})
        self.assertFalse((self.root / "bad.json").exists())
        for link in ("a", "b"):
            other = "b" if link == "a" else "a"
            self.bb.call("model_save", out=f"{base}/test/models/{link}.json", model={"parent": f"test:{other}"})
        with self.assertRaisesRegex(RuntimeError, "Cyclic"):
            self.bb.call("model_read", source=f"{base}/test/models/a.json", resolve_parent=True)
        missing = f"{base}/test/models/missing.json"
        self.bb.call("model_save", out=missing, model={"parent": "block/absent"})
        with self.assertRaisesRegex(RuntimeError, "minecraft/models/block/absent"):
            self.bb.call("uv_check", source=missing)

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
        status = self.bb.call("status")
        self.assertEqual(status["converter_source"], "external" if self.bb.converter else "bundled")
        self.assertTrue(status["converter"])
        self.assertIn("pixel_convert", status["offline"])
        if subprocess.run(["python3", "-I", "-B", "-c", "from PIL.Image import Resampling"],
                          capture_output=True, timeout=10).returncode:
            self.skipTest("pixel_convert requires Pillow with Image.Resampling in python3 -I")
        (self.root / "pixel_art_converter_v4.py").write_bytes(b"")
        self.bb.call("texture", width=32, height=16, background="01020380", out="source.png",
                     operations=[{"op": "rect", "x": 16, "y": 0, "width": 16, "height": 16, "color": "a80000"}])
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

    def test_converter_override(self):
        override = self.root / "custom.py"
        shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts/pixel_art_converter_v4.py", override)
        with Blockbench(self.root, self.root / "missing.sock", converter=override) as bb:
            status = bb.call("status")
            self.assertEqual(status["converter_source"], "external")
            self.assertTrue(status["converter"])
            bb.call("texture", width=8, height=4, background="102030", out="input.png")
            override.unlink()
            status = bb.call("status")
            self.assertFalse(status["converter"])
            self.assertNotIn("pixel_convert", status["offline"])
            with self.assertRaisesRegex(RuntimeError, "Configured converter not found"):
                bb.call("pixel_convert", source="input.png", sizes=[4], out="missing")
            self.assertFalse((self.root / "missing").exists())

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
