import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class LongVideoTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is required for movie encoding")
    def test_long_mp4(self):
        with tempfile.TemporaryDirectory() as work, Blockbench(work, Path(work) / "offline.sock") as bb:
            root = Path(work)
            bb.call("texture", width=24, height=16, background="00000000", out="clear.png")
            bb.call("texture", width=24, height=16, background="243488", out="blue.png")
            before = (root / "clear.png").read_bytes()
            frames = ["clear.png", "blue.png"] * 960
            result = bb.call("encode_animation", frames=frames, fps=50, width=12, format="mp4",
                             background="a12277", out="film", preview=False)
            report = result["capture"]
            self.assertEqual((report["frames"], report["fps"], report["duration"]), (1920, 50, 38.4))
            self.assertEqual((report["width"], report["height"]), (12, 8))
            self.assertGreater(report["mp4_maxrate_kbps"], 0)
            self.assertLess(report["mp4_maxrate_kbps"] * 1000 * report["duration"] / 8, 32 * 1024**2)
            self.assertNotIn("frames", report["settings"])
            self.assertEqual(json.loads((root / "film/capture.json").read_text()), report)
            self.assertEqual((root / "clear.png").read_bytes(), before)
            preview = bb.call("texture", source="film/preview.png")["png_base64"]
            self.assertEqual(preview, bb.call("texture", width=12, height=8, background="a12277")["png_base64"])
            movie = root / "film/animation.mp4"
            self.assertLessEqual(movie.stat().st_size, 32 * 1024**2)
            self.assertEqual(movie.read_bytes()[4:8], b"ftyp")
            if shutil.which("ffprobe"):
                check = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                                        "stream=nb_frames,avg_frame_rate,duration", "-of", "json", movie],
                                       text=True, capture_output=True, check=True, timeout=15)
                stream = json.loads(check.stdout)["streams"][0]
                self.assertEqual(int(stream["nb_frames"]), len(frames))
                self.assertEqual(stream["avg_frame_rate"], "50/1")
                self.assertAlmostEqual(float(stream["duration"]), 38.4)
            both = bb.call("encode_animation", frames=frames[:960], fps=25, format="both", out="both", preview=False)
            self.assertEqual(both["capture"]["frames"], 960)
            self.assertTrue((root / "both/animation.gif").read_bytes().startswith(b"GIF"))
            self.assertEqual((root / "both/animation.mp4").read_bytes()[4:8], b"ftyp")
            short = bb.call("encode_animation", frames=frames[:2], fps=50, format="mp4", out="short")
            self.assertNotIn("mp4_maxrate_kbps", short["capture"])

    def test_video_limits(self):
        with tempfile.TemporaryDirectory() as work, Blockbench(work, Path(work) / "offline.sock") as bb:
            bb.call("texture", width=1000, height=750, out="edge.png", preview=False)
            bb.call("texture", width=1000, height=752, out="large.png", preview=False)
            bb.call("texture", width=12, height=8, out="small.png", preview=False)
            for kind, total in [("gif", 961), ("both", 961), ("mp4", 1921)]:
                with self.subTest(kind=kind), self.assertRaises(RuntimeError):
                    bb.call("encode_animation", frames=["small.png"] * total, format=kind, out="bad")
            for kind, total, cap in [("gif", 960, 320), ("both", 960, 320), ("mp4", 1920, 1440)]:
                with self.subTest(kind=kind), self.assertRaisesRegex(RuntimeError, f"{cap} million pixels"):
                    bb.call("encode_animation", frames=["large.png"] * total, format=kind, width=100, out="bad")
            with self.assertRaisesRegex(RuntimeError, "Frame 1 has a different size"):
                bb.call("encode_animation", frames=["edge.png"] + ["small.png"] * 1919, format="mp4", out="bad")
            with self.assertRaisesRegex(RuntimeError, "relative workspace path"):
                bb.call("encode_animation", frames=["edge.png"] + ["../outside.png"] * 767, format="mp4", out="bad")
            self.assertFalse((Path(work) / "bad").exists())
