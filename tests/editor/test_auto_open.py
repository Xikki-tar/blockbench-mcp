import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import ROOT, Blockbench, binary_path


def answer_open(listener, reject=False):
    with listener.accept()[0] as connection:
        connection.settimeout(4)
        with connection.makefile("rb") as stream:
            request = json.loads(stream.readline())
        state = {"project": "demo", "instance": 101, "revision": 3, "emission": True}
        response = {"protocol": 1, "ok": not reject, "result": state, "error": "Dialog open"}
        connection.sendall(json.dumps(response).encode() + b"\n")
        return request


class AutoOpenTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.path = self.root / "example.sock"
        self.model = {"elements": []}

    def test_auto_open_policy(self):
        with Blockbench(self.root, self.path) as bb:
            self.assertFalse(bb.call("status")["auto_open"])
            first = bb.call("model_save", model=self.model, out="first.json")
            self.assertNotIn("auto_open", first)
            self.assertNotIn("auto_open", bb.call("model_read", source="first.json"))
            with self.assertRaisesRegex(RuntimeError, "Invalid auto_open"):
                bb.call("model_save", model=self.model, out="invalid.json", auto_open="true")
            self.assertFalse((self.root / "invalid.json").exists())
            with self.assertRaisesRegex(RuntimeError, "Unknown parameter"):
                bb.call("uv_check", source="first.json", auto_open=True)
        with Blockbench(self.root, self.path, auto_open=True) as bb:
            self.assertTrue(bb.call("status")["auto_open"])
            quiet = bb.call("model_save", model=self.model, out="quiet.json", auto_open=False)
            self.assertNotIn("auto_open", quiet)
            self.assertNotIn("auto_open", bb.call("model_read", source="quiet.json"))
            failed = bb.call("model_save", model=self.model, out="saved.json")
            self.assertEqual(failed["auto_open"]["status"], "failed")
            self.assertIn("not connected", failed["auto_open"]["error"])
            self.assertEqual(bb.call("model_read", source="saved.json")["model"], self.model)
            with self.assertRaisesRegex(RuntimeError, "already exists"):
                bb.call("model_save", model=self.model, out="saved.json")
            clip = bb.call("model_save", model={"animations": {}}, out="clip.json")
            self.assertEqual(clip["auto_open"]["status"], "skipped")
            self.assertTrue((self.root / "clip.json").is_file())
            bad = bb.call("model_read", source="saved.json", texture="../escape.png", auto_open=True)
            self.assertIn("relative workspace path", bad["auto_open"]["error"])

    def test_open_bundle(self):
        source = ROOT / "workspace/copper_orbit/native"
        shutil.copytree(source, self.root / "source")
        with socket.socket(socket.AF_UNIX) as listener, ThreadPoolExecutor(1) as pool:
            listener.bind(str(self.path))
            listener.settimeout(6)
            listener.listen()
            with Blockbench(self.root, self.path, instance=101, auto_open=True) as bb:
                reply = pool.submit(answer_open, listener)
                packed = bb.call("uv_pack", source="source/model.geo.json", texture="source/texture.png",
                                 animations="source/model.animation.json", out="new pack", preview=False)
                req = reply.result()
                self.assertEqual(req["action"], "project_open")
                args = req["params"]
                self.assertEqual(args["instance"], 101)
                self.assertEqual(args["source"], "new pack/model.geo.json")
                self.assertEqual(args["file_id"], str(self.root / args["source"]))
                self.assertEqual(args["name"], "new pack")
                self.assertEqual(args["texture"], "new pack/texture.png")
                self.assertIn("orbit", args["clips"]["animations"])
                self.assertEqual(packed["auto_open"]["status"], "opened")
                self.assertEqual((bb.project, bb.revision), ("demo", 3))
                reply = pool.submit(answer_open, listener, True)
                read = bb.call("model_read", source="source/model.geo.json", auto_open=True)
                self.assertEqual(reply.result()["params"]["texture"], "source/texture.png")
                self.assertEqual(read["auto_open"]["error"], "Dialog open")
                self.assertIsNone(bb.project)
                self.assertIsNone(bb.revision)
                self.assertIn("minecraft:geometry", read["model"])

    def test_select_window(self):
        config = self.root / "config"
        sockets = config / "Blockbench/bb_mcp"
        sockets.mkdir(parents=True)
        env = dict(os.environ, HOME=str(self.root), XDG_CONFIG_HOME=str(config), PATH=str(self.root))
        cmd = [binary_path(), "--workspace", self.root, "--auto-open", "call", "model_save"]
        with socket.socket(socket.AF_UNIX) as first, socket.socket(socket.AF_UNIX) as second:
            for number, listener in ((101, first), (202, second)):
                listener.bind(str(sockets / f"{number}.sock"))
                listener.listen()
                listener.settimeout(5)
            args = {"model": self.model, "out": "ambiguous.json"}
            result = json.loads(subprocess.check_output([*cmd, json.dumps(args)], env=env, timeout=5))
            self.assertIn("Multiple Blockbench", result["auto_open"]["error"])
            for listener in (first, second):
                with listener.accept()[0] as connection:
                    self.assertEqual(connection.recv(1), b"")
            with ThreadPoolExecutor(1) as pool:
                reply = pool.submit(answer_open, first)
                args.update(instance=101, out="chosen.json")
                result = json.loads(subprocess.check_output([*cmd, json.dumps(args)], env=env, timeout=5))
                self.assertEqual(result["editor"]["instance"], 101)
                self.assertEqual(reply.result()["params"]["source"], "chosen.json")

    def test_desktop_fallback(self):
        env = dict(HOME=str(self.root), PATH=str(self.root), DISPLAY=":test")
        cmd = [binary_path(), "--workspace", self.root, "--auto-open", "call", "model_save"]
        for launcher in ("flatpak", "blockbench"):
            (self.root / launcher).symlink_to(shutil.which("true"))
            args = {"model": self.model, "out": f"file with spaces {launcher}.json"}
            result = json.loads(subprocess.check_output([*cmd, json.dumps(args)], env=env, timeout=5))
            self.assertEqual(result["auto_open"]["status"], "launched")
            self.assertEqual(result["auto_open"]["launcher"], launcher)
            self.assertNotIn("editor", result)
        args.update(instance=404, out="missing.json")
        result = json.loads(subprocess.check_output([*cmd, json.dumps(args)], env=env, timeout=5))
        self.assertIn("not connected", result["auto_open"]["error"])
        del env["DISPLAY"], args["instance"]
        args.update(out="headless.json")
        result = json.loads(subprocess.check_output([*cmd, json.dumps(args)], env=env, timeout=5))
        self.assertIn("display", result["auto_open"]["error"])
