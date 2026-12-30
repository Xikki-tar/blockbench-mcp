import copy
import hashlib
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class ModelSnapshotTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=True)
        env = dict(PATH=str(self.root), HOME=str(self.root), XDG_CONFIG_HOME=str(self.root),
                   DISPLAY="", WAYLAND_DISPLAY="")
        with patch.dict(os.environ, env):
            self.bb.__enter__()
        self.addCleanup(self.bb.close)
        status = self.bb.call("status")
        self.assertIn("model_snapshot", status["offline"])
        self.assertTrue(status["auto_open"])
        self.assertFalse(status["connected"])
        self.assets = dict(source="inputs/engine.geo.json", texture="inputs/body.png", emission="inputs/light.png",
                           animations="inputs/spin.animation.json", project="inputs/working.bbmodel")
        folder = self.root / "inputs"
        folder.mkdir()
        (self.root / self.assets["source"]).write_bytes(
            b'\xef\xbb\xbf{\r\n  "minecraft:geometry": [{"bones":[{"name":"core"}]}]\r\n}\r\n')
        project = dict(meta=dict(model_format="geckolib_model"), elements=[], textures=[dict(path=str(folder))])
        self.bb.call("model_save", model=project, out=self.assets["project"], auto_open=False)
        self.bb.call("model_save", model=dict(animations=dict(spin=dict(bones={}))),
                     out=self.assets["animations"], auto_open=False)
        for key, color in (("texture", "0099ff00"), ("emission", "ff0044aa")):
            self.bb.call("texture", width=4, height=2, background=color, preview=False, out=self.assets[key])

    def snapshot(self, mode, **options):
        result = self.bb.call("model_snapshot", mode=mode, **options)
        self.assertTrue(result["ok"])
        self.assertEqual(result["mode"], mode)
        self.assertNotIn("auto_open", result)
        self.assertNotIn("editor", result)
        self.assertIsNone(self.bb.project)
        return result

    def test_roundtrip(self):
        created = self.snapshot("create", out="versions/first", **self.assets)
        self.assertEqual(created["format"], "geckolib")
        self.assertEqual(created["manifest"], "versions/first/manifest.json")
        manifest = self.root / created["manifest"]
        raw = manifest.read_text()
        self.assertNotIn(str(self.root), raw)
        self.assertNotIn("inputs", raw)
        doc = json.loads(raw)
        self.assertEqual(doc["files"], created["entries"])
        self.assertEqual(doc["version"], "0.1.0")
        self.assertEqual(len(created["files"]), 6)
        files = {item["role"]: item["file"] for item in doc["files"]}
        self.assertEqual(files, dict(model="model.geo.json", texture="texture.png", emission="emission.png",
                                     animations="model.animation.json", project="project.bbmodel"))
        original = {p.name: p.read_bytes() for p in manifest.parent.iterdir()}
        verified = self.snapshot("verify", source="versions/first")
        restored = self.snapshot("restore", source="versions/first", out="copies/resume")
        self.assertEqual(verified["entries"], restored["entries"])
        self.assertEqual(verified["entries"], created["entries"])
        self.assertEqual(len(restored["files"]), 5)
        self.assertEqual(restored["total_bytes"], sum(item["bytes"] for item in created["entries"]))
        for item in created["entries"]:
            key = "source" if item["role"] == "model" else item["role"]
            expected = (self.root / self.assets[key]).read_bytes()
            self.assertEqual(item["bytes"], len(expected))
            self.assertEqual(item["sha256"], hashlib.sha256(expected).hexdigest())
            self.assertEqual(original[item["file"]], expected)
            self.assertEqual((self.root / "copies/resume" / item["file"]).read_bytes(), expected)
        self.assertEqual({p.name: p.read_bytes() for p in manifest.parent.iterdir()}, original)

    def test_standalone(self):
        self.bb.call("model_save", out="variant.json", model=dict(parent="example:block/other"), auto_open=False)
        for source, kind, file in (("variant.json", "java", "model.json"),
                                   (self.assets["project"], "bbmodel", "model.bbmodel")):
            created = self.snapshot("create", source=source, out=kind)
            self.assertEqual(created["format"], kind)
            self.assertEqual(created["entries"][0]["file"], file)
            self.assertNotIn(str(self.root), (self.root / created["manifest"]).read_text())
            self.snapshot("verify", source=kind)
            result = self.snapshot("restore", source=kind, out=kind + "_copy")
            self.assertEqual(result["files"], [kind + "_copy/" + file])
            self.assertEqual((self.root / result["files"][0]).read_bytes(), (self.root / source).read_bytes())

    def test_no_overwrite(self):
        self.snapshot("create", out="archive", **self.assets)
        existing = self.root / "existing"
        existing.mkdir()
        marker = existing / "keep"
        marker.write_bytes(b"keep")
        (self.root / "linked").symlink_to(existing, target_is_directory=True)
        for folder in ("archive", "existing", "../outside", "linked/new", self.assets["source"]):
            with self.subTest(folder=folder, mode="create"), self.assertRaises(RuntimeError):
                self.snapshot("create", out=folder, **self.assets)
            with self.subTest(folder=folder, mode="restore"), self.assertRaises(RuntimeError):
                self.snapshot("restore", source="archive", out=folder)
        with self.assertRaises(RuntimeError):
            self.snapshot("restore", source="archive", out="archive/sub/extra")
        self.assertFalse((existing / "new").exists())
        self.assertEqual(marker.read_bytes(), b"keep")
        self.snapshot("verify", source="archive")

    def test_content_mismatch(self):
        self.snapshot("create", out="archive", **self.assets)
        model = self.root / "archive/model.geo.json"
        raw = model.read_bytes()
        for data, reason in ((raw.replace(b"core", b"ball"), "SHA-256"), (raw[:-1], "size")):
            model.write_bytes(data)
            for mode in ("verify", "restore"):
                options = {"out": "copy/subfolder"} if mode == "restore" else {}
                with self.subTest(reason=reason, mode=mode), self.assertRaisesRegex(RuntimeError, reason):
                    self.snapshot(mode, source="archive", **options)
        self.assertFalse((self.root / "copy").exists())
        other = b'{"elements":[]}'
        model.write_bytes(other)
        manifest = self.root / "archive/manifest.json"
        doc = json.loads(manifest.read_text())
        doc["files"][0].update(bytes=len(other), sha256=hashlib.sha256(other).hexdigest())
        manifest.write_text(json.dumps(doc))
        with self.assertRaisesRegex(RuntimeError, "format mismatch"):
            self.snapshot("restore", source="archive", out="copy/subfolder")
        self.assertFalse((self.root / "copy").exists())

    def test_bad_manifest(self):
        self.snapshot("create", out="archive", **self.assets)
        path = self.root / "archive/manifest.json"
        base = json.loads(path.read_text())
        invalid = [dict(base, version="1.0.0"), dict(base, files=[]), dict(base, extra=True),
                   dict(base, files=base["files"][1:]), dict(base, files=base["files"][:1] * 2)]
        for patch in (dict(file="../inputs/engine.geo.json"), dict(file=str(self.root / self.assets["source"])),
                      dict(role="extra"), dict(file="texture.png"), dict(sha256="x"*64),
                      dict(bytes=0), dict(bytes=32*1024*1024+1), dict(extra=True)):
            doc = copy.deepcopy(base)
            doc["files"][0].update(patch)
            invalid.append(doc)
        too_big = copy.deepcopy(base)
        for item in too_big["files"]:
            item["bytes"] = 32*1024*1024
        invalid.append(too_big)
        for index, content in enumerate([json.dumps(doc) for doc in invalid] + ["{", " " * 16385]):
            path.write_text(content)
            with self.subTest(index=index), self.assertRaises(RuntimeError):
                self.snapshot("restore", source="archive", out="unexpected")
        self.assertFalse((self.root / "unexpected").exists())

    def test_bad_directory(self):
        self.snapshot("create", out="archive", **self.assets)
        root = self.root / "archive"
        target = root / "texture.png"
        target.unlink()
        with self.assertRaises(RuntimeError):
            self.snapshot("verify", source="archive")
        target.symlink_to(self.root / self.assets["texture"])
        with self.assertRaises(RuntimeError):
            self.snapshot("restore", source="archive", out="copy")
        target.unlink()
        target.write_bytes((self.root / self.assets["texture"]).read_bytes())
        (root / "extra").write_bytes(b"unexpected")
        with self.assertRaises(RuntimeError):
            self.snapshot("verify", source="archive")
        (root / "extra").unlink()
        (self.root / "alias").symlink_to(root, target_is_directory=True)
        with self.assertRaises(RuntimeError):
            self.snapshot("verify", source="alias")
        (root / "manifest.json").rename(self.root / "moved.json")
        (root / "manifest.json").symlink_to(self.root / "moved.json")
        with self.assertRaises(RuntimeError):
            self.snapshot("verify", source="archive")
        self.assertFalse((self.root / "copy").exists())

    def test_bad_request(self):
        (self.root / "broken.png").write_bytes(b"not an image")
        (self.root / "broken.bbmodel").write_bytes(b'{"elements":[]}')
        (self.root / "alias.json").symlink_to(self.root / self.assets["source"])
        for patch in (dict(source=self.assets["animations"]), dict(source="alias.json"),
                      dict(source="../file.json"), dict(source=self.assets["project"]), dict(texture="broken.png"),
                      dict(animations=self.assets["source"]), dict(project="broken.bbmodel"),
                      dict(project=self.assets["source"]), dict(emission="broken.png"), dict(auto_open=True)):
            with self.subTest(patch=patch), self.assertRaises(RuntimeError):
                self.snapshot("create", out="partial/branch", **{**self.assets, **patch})
        self.assertFalse((self.root / "partial").exists())
        self.snapshot("create", out="archive", **self.assets)
        for mode, options in (("delete", {}), ("create", {}), ("restore", {}), ("verify", {"out": "unexpected"}),
                              ("restore", {"out": "unexpected", "project": self.assets["project"]}),
                              ("verify", {"texture": self.assets["texture"]})):
            with self.subTest(mode=mode, options=options), self.assertRaises(RuntimeError):
                self.snapshot(mode, source="archive", **options)
        self.assertFalse((self.root / "unexpected").exists())
