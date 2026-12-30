import json
import resource
import socketserver
import sys
import tempfile
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class CaptureHandler(socketserver.StreamRequestHandler):
    def handle(self):
        packet = json.loads(self.rfile.readline())
        action, args = packet["action"], packet["params"]
        self.server.calls.append((action, args))
        if action == "begin_capture":
            result = {"token": "test", "length": 2, "revision": 7}
        elif action == "capture_frame" and args["token"] == "test":
            if self.server.fail_at == args["time"]:
                return
            result = {"project": self.server.project, "data": self.server.png, "center": args.get("center", [1, 2, 3]),
                      "span": args.get("span", 18)}
        elif action == "end_capture" and args["token"] == "test":
            result = {}
        else:
            raise AssertionError(action)
        reply = json.dumps({"protocol": 1, "ok": True, "result": result}).encode()
        self.wfile.write(reply + b"\n")


class RenderFramesTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.target = self.root / "batch"
        self.server = socketserver.UnixStreamServer(str(self.root / "mock.sock"), CaptureHandler)
        self.addCleanup(self.server.server_close)
        self.server.calls = []
        self.server.fail_at = None
        self.server.project = "demo"
        worker = threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True)
        worker.start()
        self.addCleanup(worker.join)
        self.addCleanup(self.server.shutdown)
        self.bb = Blockbench(self.root, self.root / "mock.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.server.png = self.bb.call("texture", width=64, height=64, background="00000000")["png_base64"]
        self.args = dict(project="demo", revision=7, instance=15, animation="spin", times=[1.0, 0.1, 2, 0.1],
                         out="batch", size=64, background="552299", overlays=["pulse"])

    def test_resume_frames(self):
        self.server.fail_at = 2
        with self.assertRaisesRegex(RuntimeError, "Frame 2"):
            self.bb.call("render_frames", **self.args)
        self.assertEqual(self.server.calls[-1], ("end_capture", {"instance": 15, "token": "test"}))
        first = self.target / "frame_0000.png"
        stamp = first.stat().st_mtime_ns
        self.assertEqual(len(list(self.target.glob("*.png"))), 2)
        manifest = json.loads((self.target / "capture.json").read_text())
        self.assertEqual(manifest["request"], self.args)
        self.assertNotIn("center", self.server.calls[1][1])
        self.assertEqual(self.server.calls[2][1]["center"], [1, 2, 3])
        self.server.calls.clear()
        self.server.fail_at = None
        with self.assertRaises(RuntimeError):
            self.bb.call("render_frames", **self.args)
        for change in (dict(project="other"), dict(revision=8), dict(animation="other"), dict(yaw=35),
                       dict(times=[0, 1]), dict(overlays=[]), dict(instance=21), dict(size=128)):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.bb.call("render_frames", **{**self.args, **change}, resume=True)
        self.assertEqual(self.server.calls, [])
        result = self.bb.call("render_frames", **self.args, resume=True)
        self.assertEqual((result["captured"], result["reused"]), (2, 2))
        self.assertEqual(result["frames"], [f"batch/frame_{i:04}.png" for i in range(4)])
        self.assertEqual(first.stat().st_mtime_ns, stamp)
        samples = [data for command, data in self.server.calls if command == "capture_frame"]
        self.assertEqual([s["time"] for s in samples], [2, 0.1])
        self.assertTrue(all(s["center"] == [1, 2, 3] and s["span"] == 18 for s in samples))
        self.assertEqual(self.bb.call("texture", source=result["frames"][0])["png_base64"],
                         self.bb.call("texture", width=64, height=64, background="552299")["png_base64"])
        self.assertEqual(self.bb.call("render_frames", **self.args, resume=True)["reused"], 4)
        first.unlink()
        retried = self.bb.call("render_frames", **self.args, resume=True)
        self.assertEqual((retried["captured"], retried["reused"]), (1, 3))

    def test_camera_path(self):
        steps = [dict(yaw=20, center=[0, 3, 0], span=10), {}, dict(yaw=90, pitch=90), dict(distance=90)]
        settings = dict(**self.args, pitch=10, center=[0, 0, 0], span=20, camera_path=steps)
        self.server.fail_at = 2
        with self.assertRaisesRegex(RuntimeError, "Frame 2"):
            self.bb.call("render_frames", **settings)
        samples = [data for command, data in self.server.calls if command == "capture_frame"]
        self.assertEqual(samples[0]["center"], [0, 3, 0])
        self.assertEqual(samples[0]["span"], 10)
        self.assertEqual(samples[1]["center"], [0, 0, 0])
        self.assertEqual(samples[1]["span"], 20)
        self.assertNotIn("yaw", samples[1])
        self.assertNotIn("camera_path", samples[0])
        self.assertNotIn("times", samples[0])
        self.server.calls.clear()
        self.server.fail_at = None
        changed = dict(settings, camera_path=steps[:-1] + [dict(distance=91)])
        with self.assertRaisesRegex(RuntimeError, "parameters differ"):
            self.bb.call("render_frames", **changed, resume=True)
        self.assertEqual(self.server.calls, [])
        result = self.bb.call("render_frames", **settings, resume=True)
        self.assertEqual((result["captured"], result["reused"]), (2, 2))
        after = [data for command, data in self.server.calls if command == "capture_frame"]
        self.assertEqual(after[0], samples[2])
        self.assertEqual((after[0]["yaw"], after[0]["pitch"]), (90, 90))
        self.assertNotIn("yaw", after[1])
        self.assertEqual((after[1]["pitch"], after[1]["distance"]), (10, 90))

    @unittest.skipUnless(hasattr(resource, "prlimit"), "Requires per-process file size limits")
    def test_interrupted_write(self):
        self.server.fail_at = 0.1
        with self.assertRaisesRegex(RuntimeError, "Frame 1"):
            self.bb.call("render_frames", **self.args)
        first = self.target / "frame_0000.png"
        size = first.stat().st_size
        self.assertGreater(size, 65)
        before = first.read_bytes()
        self.server.fail_at = None
        resource.prlimit(self.bb.process.pid, resource.RLIMIT_CORE, (0, 0))
        resource.prlimit(self.bb.process.pid, resource.RLIMIT_FSIZE, (size - 1, size - 1))
        with self.assertRaises(RuntimeError):
            self.bb.call("render_frames", **self.args, resume=True)
        self.bb.close()
        self.assertFalse((self.target / "frame_0001.png").exists())
        self.assertTrue((self.target / "frame_0001.sha256").is_file())
        with Blockbench(self.root, self.root / "mock.sock") as client:
            result = client.call("render_frames", **self.args, resume=True)
        self.assertEqual((result["captured"], result["reused"]), (3, 1))
        self.assertEqual(first.read_bytes(), before)
        self.assertEqual((self.target / "frame_0001.png").read_bytes(), before)

    def test_invalid_batch(self):
        for change in (dict(times=[]), dict(times=["0"]), dict(times=[-1]), dict(times=[0]*1921),
                       dict(times=[0]*611, size=1536), dict(span=0), dict(center=[0, 0]), dict(gain=3),
                       dict(size=63), dict(size=1537), dict(out="../other"), dict(resume=True),
                       dict(overlays=[1]), dict(overlays=["pulse"]*9), dict(camera_path=[{}]),
                       dict(camera_path=[dict(pitch=91)]*4), dict(camera_path=[dict(yaw="90")]*4),
                       dict(camera_path=[dict(size=64)]*4), dict(camera_path=[None]*4)):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.bb.call("render_frames", **{**self.args, **change})
        self.assertEqual(self.server.calls, [])
        with self.assertRaisesRegex(RuntimeError, "1000"):
            self.bb.call("render_frames", **{**self.args, "times": [0.1, 1000.0001]})
        self.assertEqual(self.server.calls, [])
        with self.assertRaisesRegex(RuntimeError, "Time outside clip"):
            self.bb.call("render_frames", **{**self.args, "times": [0.1, 1000]})
        self.assertEqual([cmd for cmd, _ in self.server.calls], ["begin_capture", "end_capture"])
        self.assertFalse(self.target.exists())
        self.server.project = "another"
        with self.assertRaisesRegex(RuntimeError, "Unexpected project"):
            self.bb.call("render_frames", **self.args)
        self.assertEqual(self.server.calls[-1][0], "end_capture")
        self.assertFalse(self.target.exists())

    def test_damaged_batch(self):
        self.bb.call("render_frames", **self.args)
        self.server.calls.clear()
        png = self.target / "frame_0000.png"
        backup = png.read_bytes()
        png.write_bytes(backup + b"x")
        with self.assertRaisesRegex(RuntimeError, "Checksum mismatch"):
            self.bb.call("render_frames", **self.args, resume=True)
        self.assertEqual(png.read_bytes(), backup + b"x")
        png.unlink()
        png.symlink_to(self.target / "frame_0001.png")
        with self.assertRaises(RuntimeError):
            self.bb.call("render_frames", **self.args, resume=True)
        png.unlink()
        png.write_bytes(backup)
        (self.target / "foreign").touch()
        with self.assertRaises(RuntimeError):
            self.bb.call("render_frames", **self.args, resume=True)
        (self.target / "foreign").unlink()
        (self.target / "frame_0000.sha256").unlink()
        with self.assertRaisesRegex(RuntimeError, "Missing checksum"):
            self.bb.call("render_frames", **self.args, resume=True)
        self.assertEqual(self.server.calls, [])
