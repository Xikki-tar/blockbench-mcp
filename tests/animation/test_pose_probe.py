import json
import math
import socketserver
import sys
import tempfile
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


def world_pose(index, time):
    center = [index / 40, 4.5 - 2 * time, 1.25 * time]
    if index == 0:
        return dict(center=center)
    angle = time * math.pi / 2
    sn, cs = math.sin(angle), math.cos(angle)
    return dict(center=center, axes=[[3 * cs, 3 * sn, 0], [-8 * sn, 8 * cs, 0], [1, 2, -4]])


class ProbeHandler(socketserver.StreamRequestHandler):
    def handle(self):
        packet = json.loads(self.rfile.readline())
        action, args = packet["action"], packet["params"]
        server = self.server
        server.calls.append((action, args))
        result, error = {}, None
        if action == "begin_capture":
            server.saved = server.time
            server.time = 0
            result = dict(token="session", length=4, revision=5)
            if server.filtered:
                server.targets = [server.lookup[key] for key in args["probe"]]
                result["probe"] = [server.nodes[i] for i in server.targets]
        elif action == "capture_frame" and args["token"] == "session":
            server.time = args["time"]
            if server.time == server.fail_at:
                error = "Frame interrupted"
            elif server.filtered:
                result["poses"] = [world_pose(i, server.time) for i in server.targets]
            elif args.get("size") != 64:
                error = "Expected a legacy capture frame"
        elif action == "scene" and not server.filtered:
            start = args["offset"]
            page = [node.copy() for node in server.nodes[start:start + min(args["limit"], 1024)]]
            if args.get("pose"):
                for i, node in enumerate(page, start):
                    node["world"] = world_pose(i, server.time)
                    if server.changed == i:
                        node["id"] = "replacement"
            result = dict(total=len(server.nodes), elements=page)
        elif action == "end_capture" and args["token"] == "session":
            server.time = server.saved
            server.saved = None
        else:
            error = f"Unexpected request {action}"
        self.wfile.write(json.dumps(dict(protocol=1, ok=error is None, result=result, error=error)).encode() + b"\n")


class PoseProbeTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        sock = root / "probe.sock"
        self.server = socketserver.UnixStreamServer(str(sock), ProbeHandler)
        self.addCleanup(self.server.server_close)
        self.server.calls = []
        self.server.time = 1.125
        self.server.saved = self.server.fail_at = self.server.changed = None
        self.server.filtered = True
        nodes = [dict(id=f"id_{i}", name=f"part_{i}", type="cube" if i else "group") for i in range(2705)]
        nodes[31]["name"] = nodes[-2]["name"] = "duplicate"
        nodes[44]["name"] = "id_0"
        self.server.nodes = nodes
        self.server.lookup = {node["name"]: i for i, node in enumerate(nodes)}
        self.server.lookup.update({node["id"]: i for i, node in enumerate(nodes)})
        worker = threading.Thread(target=self.server.serve_forever, args=(0.01,), daemon=True)
        worker.start()
        self.addCleanup(worker.join)
        self.addCleanup(self.server.shutdown)
        self.bb = Blockbench(root, sock)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.args = dict(project="demo", revision=5, instance=72, animation="spin", times=[1.875, 0, 4, 0.875, 2, 1.875])

    def assert_restored(self):
        self.assertEqual(self.server.time, 1.125)
        self.assertIsNone(self.server.saved)
        self.assertEqual(self.server.calls[-1], ("end_capture", {"instance": 72, "token": "session"}))
        self.assertEqual(sum(cmd == "end_capture" for cmd, _ in self.server.calls), 1)
        self.server.calls.clear()

    def test_world_offsets(self):
        indices = [6, 25, 32, 63, 70, 1023, 1024, 1025, 1064, 2000, 2500, 2704]
        points = [dict(target=f"part_{i}", offset=[0.5, -0.4, 0.125]) for i in indices]
        points.extend([dict(target="part_6", offset=[-0.5, -0.4, 0.125]),
                       dict(target="id_6", offset=[0.5, -0.4, 0.125])])
        pairs = [dict(a=0, b=len(indices), distance=3, tolerance=1e-10),
                 dict(a=0, b=len(indices) + 1, distance=0, tolerance=0)]
        samples = []
        for mode in ("filtered", "scene"):
            self.server.filtered = mode == "filtered"
            report = self.bb.call("pose_probe", **self.args, points=points, pairs=pairs)
            self.assertTrue(report["ok"], report["pairs"])
            self.assertEqual(report["mode"], mode)
            self.assertEqual(report["measurements"], len(points) * len(self.args["times"]))
            self.assertEqual([row["time"] for row in report["samples"]], self.args["times"])
            for row in report["samples"]:
                self.assertEqual(len(row["points"]), len(points))
                t = row["time"]
                cs, sn = math.cos(t * math.pi / 2), math.sin(t * math.pi / 2)
                for i, world in zip(indices, row["points"][:len(indices)], strict=True):
                    expected = [i / 40 + 1.5 * cs + 3.2 * sn + 0.125,
                                4.75 - 2 * t + 1.5 * sn - 3.2 * cs, 1.25 * t - 0.5]
                    self.assertLess(math.dist(world, expected), 1e-12)
            samples.append(report["samples"])
            self.assert_restored()
        self.assertEqual(samples[0], samples[1])

    def test_group_origin(self):
        points = [dict(target="id_0"), dict(position=[0, 4.5, 0])]
        report = self.bb.call("pose_probe", **self.args, points=points, pairs=[dict(a=0, b=1)], samples=False)
        self.assertFalse(report["ok"])
        self.assertEqual(report["samples"], [])
        pair = report["pairs"][0]
        self.assertEqual((pair["min"], pair["worst_time"]), (0, 4))
        self.assertAlmostEqual(pair["max_error"], math.hypot(8, 5))
        self.assert_restored()
        points[0]["offset"] = [0.25, 0, 0]
        with self.assertRaisesRegex(RuntimeError, "Offsets require a cube"):
            self.bb.call("pose_probe", **self.args, points=points)
        self.assert_restored()

    def test_legacy_targets(self):
        self.server.filtered = False
        self.server.changed = 1024
        for target, reason in [("duplicate", "Ambiguous"), ("missing", "Unknown target"),
                               ("id_0", "Group origins"), ("part_1024", "Target changed")]:
            with self.subTest(target=target), self.assertRaisesRegex(RuntimeError, reason):
                self.bb.call("pose_probe", **self.args, points=[dict(target=target)])
            self.assert_restored()

    def test_capture_cleanup(self):
        self.server.fail_at = 2
        for filtered in (True, False):
            self.server.filtered = filtered
            with self.subTest(filtered=filtered), self.assertRaisesRegex(RuntimeError, "Frame interrupted"):
                self.bb.call("pose_probe", **self.args, points=[dict(target="part_6")])
            self.assert_restored()
        with self.assertRaisesRegex(RuntimeError, "outside"):
            self.bb.call("pose_probe", **{**self.args, "times": [5]}, points=[dict(target="part_6")])
        self.assertEqual([op for op, _ in self.server.calls], ["begin_capture", "end_capture"])
        self.assert_restored()
