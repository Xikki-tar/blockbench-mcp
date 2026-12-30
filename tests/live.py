import base64
import itertools
import math
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from scripts.effects.geodesic_shell import geodesic_shell
from scripts.effects.glow import glow
from scripts.effects.tesseract import tesseract
from scripts.blockbench import Blockbench
from scripts.examples.copper_orbit import build


def rejected(action, message):
    try:
        action()
    except RuntimeError as error:
        if message.lower() in str(error).lower():
            return
        raise
    raise AssertionError(f"Expected failure containing {message}")


def test_faces(bb):
    bb.open_project(name="face_test", format="geckolib", width=16, height=16)
    face = {"cube": "panel", "side": "south"}
    with bb.batch() as add:
        add({"op": "group", "name": "root_bone"})
        add({"op": "cube", "parent": "root_bone", "name": "panel", "from": [0, 0, 0],
             "to": [3, 2, 1], "faces": {"all": None, "south": {"uv": [5, 6, 3, 9], "rotation": 90}}})
    patch = bb.live("texture", face=face)
    assert (patch["width"], patch["height"], patch["face"]["shared"]) == (3, 2, 0)
    stamp = {"op": "stamp", "x": 0, "y": 0, "rows": ["ABC", "DEF"],
             "palette": dict(zip("ABCDEF", ["ff0000", "00ff00", "0000ff", "ffff00", "00ffff", "ff00ff"]))}
    bb.paint([stamp], face=face, out="marked.png")
    ref = bb.call("texture", width=3, height=2, operations=[stamp])
    assert bb.live("texture", face=face)["png_base64"] == ref["png_base64"]
    expected = bb.call("texture", width=16, height=16, background="b49cd6",
                       operations=[{**stamp, "x": 3, "y": 6, "rows": ["FC", "EB", "DA"]}])
    assert (bb.workspace / "marked.png").read_bytes() == base64.b64decode(expected["png_base64"])
    bb.live("history", direction="undo")
    assert bb.live("texture", face=face)["png_base64"] == patch["png_base64"]
    bb.live("history", direction="redo")
    assert bb.live("texture", face=face)["png_base64"] == ref["png_base64"]
    stale = bb.revision
    bb.live("edit", operations=[{"op": "uv", "target": "panel", "faces": {"north": [3, 7, 4, 9]}}])
    assert bb.live("texture", face=face)["face"]["shared"] == 1
    rejected(lambda: bb.paint([stamp], face=face), "other faces")
    bb.paint([stamp], face=face, allow_shared=True)
    rejected(lambda: bb.call("history", project=bb.project, revision=stale, instance=bb.instance,
                             direction="undo"), "stale")
    rejected(lambda: bb.live("edit", operations=[
        {"op": "cube", "name": "rollback", "from": [0, 0, 0], "to": [1, 1, 1]},
        {"op": "remove", "target": "missing"}
    ]), "unknown element")
    assert bb.live("scene")["cubes"] == 1
    bb.live("history", direction="undo")
    assert bb.live("scene")["cubes"] == 1
    print("OK face orientation, atlas, sharing, stale revision, rollback, undo/redo")


def face_images(bb):
    result = []
    for element in bb.live("scene", detail="full")["elements"]:
        for side, visible in sorted(element.get("faces", {}).items()):
            if visible is not None:
                patch = bb.live("texture", face={"cube": element["id"], "side": side})
                result.append((side, patch["width"], patch["height"], patch["png_base64"]))
    return result


def test_export(bb):
    report = build(bb)
    assert report["faces"] == 198 and report["checked_edges"] == 300
    assert report["stretched"] == report["different_edges"] == 0
    before = bb.render(size=256)["png_base64"]
    bb.live("playback", mode="seek", time=0.5, animation="orbit")
    assert before != bb.render(size=256)["png_base64"]
    bb.live("playback", mode="stop")
    originals = face_images(bb)
    assert len(originals) == 198
    bb.export("native")
    bb.export("editable", "bbmodel")
    packed = bb.live("uv_pack", density=2, out="packed", preview=False)
    assert packed["report"]["worst_ratio"] == 1
    assert "packed/model.animation.json" in packed["files"]
    old = bb.project
    bb.open_project(source="editable/model.bbmodel")
    assert bb.render(size=256)["png_base64"] == before
    rejected(lambda: bb.call("render", instance=bb.instance, project=old), "project changed")
    for folder in ("native", "packed"):
        state = bb.open_project(source=f"{folder}/model.geo.json", texture=f"{folder}/texture.png",
                                animations=f"{folder}/model.animation.json")
        assert state["cubes"] == 41 and len(state["animations"]) == 1
        assert bb.live("uv_check")["different_edges"] == 0
        if folder == "native":
            assert bb.render(size=256)["png_base64"] == before
        else:
            assert face_images(bb) == originals
    print("OK animated project, render, UV, packing, preserved clips, BBModel and native round trips")


def check_pose(bb, t, radius, center, rail):
    bb.live("playback", mode="seek", animation="tesseract_rotate", time=t)
    s, c = math.sin(math.tau * t / 7.68), math.cos(math.tau * t / 7.68)
    ideal = []
    for x, y, z, w in itertools.product((-1, 1), repeat=4):
        r = 2 * radius / (3 - x * s - w * c)
        p = (x * c - w * s, y * c + z * s, z * c - y * s)
        ideal.append([v * r + o for v, o in zip(p, center)])
    joints, ends = [], []
    for element in bb.live("scene", pose=True)["elements"]:
        if "world" not in element:
            continue
        vectors = element["world"]["axes"]
        position = element["world"]["center"]
        lengths = sorted(math.hypot(*v) for v in vectors)
        if lengths[0] > lengths[2] - 1e-5:
            if math.dist(position, center) > 1e-5:
                joints.append(position)
        else:
            assert abs(lengths[0] - lengths[1]) < 1e-5
            axis = max(vectors, key=lambda a: math.hypot(*a))
            for sign in (-1, 1):
                ends.append([o + sign * v * radius / rail for v, o in zip(axis, position)])
    assert len(joints) == 16 and len(ends) == 64
    error = max(min(math.dist(p, q) for q in joints) for p in ideal)
    drift = max(min(math.dist(p, q) for q in joints) for p in ends)
    return error, drift


def test_rig(bb):
    report = tesseract(bb, source="native/model.geo.json", bone="outer",
                     texture="native/texture.png", out="rotating")
    assert report["center"] == [0, 8, 0] and report["radius"] == 6
    state = bb.open_project(name="test_spin", source="rotating/model.geo.json",
                            texture="rotating/texture.png", animations="rotating/model.animation.json")
    assert state["cubes"] == 48 and state["groups"] == 26
    camera = dict(size=160, center=report["center"], distance=38, span=32, pitch=-35.26, yaw=45)
    samples = [0, 0.04, 0.16, 0.8, 0.96, 1.92, 3.84, 5.76, 6.72, 7.64, 7.68]
    for t in samples:
        error, drift = check_pose(bb, t, 6, report["center"], 10)
        assert max(error, drift) < 0.01, (t, error, drift)
        if t == 0:
            start = bb.render(**camera)["png_base64"]
    assert start == bb.render(**camera)["png_base64"]
    check_pose(bb, 0.8, 6, report["center"], 10)
    before = bb.render(**camera)["png_base64"]
    assert before != start
    rejected(lambda: bb.render_animation("tesseract_rotate", "invalid", duration=8), "interval")
    assert not (bb.workspace / "invalid").exists() and bb.render(**camera)["png_base64"] == before
    meta = bb.render_animation("tesseract_rotate", "movie", duration=0.16, fps=25, format="both", **camera)
    assert meta["capture"]["frames"] == 4 and meta["capture"]["margin"] > 0
    assert (bb.workspace / "movie/animation.gif").read_bytes()[:3] == b"GIF"
    assert (bb.workspace / "movie/animation.mp4").read_bytes()[4:8] == b"ftyp"
    assert bb.render(**camera)["png_base64"] == before
    lift = {"animation_length": 1, "loop": True, "bones": {
        "outer": {"position": {"0.0": {"vector": [0, 0, 0]}, "0.5": {"vector": [0, 2, 0]},
                               "1.0": {"vector": [0, 0, 0]}}}
    }}
    bb.live("edit", operations=[{"op": "animation", "name": "lift", "clip": lift}])
    seek = dict(mode="seek", time=1.5, animation="tesseract_rotate")
    bb.live("playback", **seek)
    base = [e["world"]["center"] for e in bb.live("scene", pose=True)["elements"] if "world" in e]
    bb.live("playback", **seek, overlays=["lift"])
    raised = [e["world"]["center"] for e in bb.live("scene", pose=True)["elements"] if "world" in e]
    assert len(base) == len(raised) == 48
    for (x, y, z), point in zip(base, raised):
        assert math.dist((x, y + 2, z), point) < 1e-5
    with_lift = bb.render(**camera)["png_base64"]
    rejected(lambda: bb.render_animation("tesseract_rotate", "bad", overlays=["lift", "lift"]), "Repeated")
    bb.render_animation("tesseract_rotate", "combined", overlays=["lift"], duration=0.16, **camera)
    bb.render_animation("tesseract_rotate", "single", duration=0.16, **camera)
    assert (bb.workspace / "combined/animation.gif").read_bytes() != (bb.workspace / "single/animation.gif").read_bytes()
    assert bb.render(**camera)["png_base64"] == with_lift
    print("OK 4D trajectory, edge alignment, loop, combined clips, GIF/MP4 and timeline restoration")


def test_glow(bb):
    report = glow(bb, source="rotating/model.geo.json", texture="rotating/texture.png",
                     animations="rotating/model.animation.json", animation="tesseract_rotate",
                     bone="outer", radius=6, edges=True, sparks=6, out="lit")
    assert report["edge_planes"] == 112
    settings = dict(source="lit/model.geo.json", texture="lit/base.png", animations="lit/model.animation.json")
    state = bb.open_project(name="lit", emission="lit/emission.png", **settings)
    assert state["emission"] and state["resolution"] == [128, 128]
    audit = bb.live("uv_check", limit=1)
    assert audit["faces"] == report["report"]["faces"] and audit["stretched"] == 0
    camera = dict(size=192, center=[0, 8, 0], distance=62, span=42, pitch=16, yaw=28,
                  ambient=0.6, background="12101c")
    seek = dict(animation="tesseract_rotate", mode="seek", time=0.0)
    bb.live("playback", **seek)
    lit = bb.render(**camera)
    assert "light_data" not in lit and "data" not in lit
    plain = bb.render(**camera, gain=0)["png_base64"]
    assert lit["png_base64"] != plain
    rejected(lambda: bb.render(gain=2.1, **camera), "gain")
    rejected(lambda: bb.render_animation("tesseract_rotate", "bad_light", ambient=-1, duration=0.16), "ambient")
    assert not (bb.workspace / "bad_light").exists()
    assert bb.render(**camera)["png_base64"] == lit["png_base64"]
    shot = bb.render_animation("tesseract_rotate", "lit_movie", duration=0.16, fps=25, preview=True, **camera)
    assert shot["capture"]["margin"] > 0 and shot["png_base64"] == lit["png_base64"]
    bb.open_project(name="plain", **settings)
    bb.live("playback", **seek)
    assert bb.render(**camera)["png_base64"] == plain
    print("OK glow pass, UV layout, preview, timeline restoration and project isolation")


def test_java(bb):
    bb.open_project(name="java_test", format="java", width=32, height=32)
    with bb.batch() as add:
        add({"op": "cube", "name": "unit", "from": [2, 2, 2], "to": [14, 14, 14],
             "faces": {"all": [2, 2, 26, 26]}})
    bb.paint([{"op": "line", "x": 2, "y": 2, "x2": 25, "y2": 25, "color": "a62828"}])
    before = bb.render(size=256)["png_base64"]
    bb.export("java")
    state = bb.open_project(source="java/model.json", texture="java/texture.png")
    assert state["cubes"] == 1 and bb.live("uv_check")["stretched"] == 0
    assert bb.render(size=256)["png_base64"] == before
    print("OK Java model and texture round trip")


def test_auto_open(bb):
    with Blockbench(bb.workspace, bb.socket, bb.instance, auto_open=True) as auto:
        model = auto.call("model_read", source="native/model.geo.json")["model"]
        assert auto.project is None
        saved = auto.call("model_save", model=model, out="copy.geo.json", texture="native/texture.png",
                          animations="native/model.animation.json")
        assert saved["auto_open"]["status"] == "opened"
        assert saved["editor"]["cubes"] == 41 and saved["editor"]["animations"][0]["name"] == "orbit"
        project = auto.project
        auto.paint([{"op": "pixel", "x": 0, "y": 0, "color": "db8325"}])
        after = auto.live("texture")["png_base64"]
        revision = auto.revision
        packed = auto.live("uv_pack", density=2, out="auto_pack", preview=False)
        assert auto.project != project and auto.project == packed["editor"]["project"]
        assert packed["editor"]["animations"][0]["name"] == "orbit"
        again = auto.call("model_read", source="copy.geo.json", auto_open=True)
        assert again["auto_open"]["status"] == "reused"
        assert auto.project == project and auto.revision == revision
        assert after == auto.live("texture")["png_base64"]
        quiet = auto.export("auto_quiet", "bbmodel")
        assert "auto_open" not in quiet and auto.project == project
        exported = auto.export("auto_editable", "bbmodel", auto_open=True)
        assert exported["editor"]["cubes"] == 41 and auto.project != project
        copy = auto.call("project_copy", source=exported["files"][0], out="half_orbit.bbmodel", scale=0.5)
        assert auto.project == copy["editor"]["project"] != exported["editor"]["project"]
        assert copy["editor"]["cubes"] == exported["editor"]["cubes"]
        assert copy["editor"]["animations"][0]["name"] == "orbit"
        spin = tesseract(auto, source="native/model.geo.json", bone="outer",
                         texture="native/texture.png", out="auto_spin")
        assert spin["editor"]["animations"][0]["name"] == "tesseract_rotate"
        lit = glow(auto, source="auto_spin/model.geo.json", texture="auto_spin/texture.png",
                        animations="auto_spin/model.animation.json", animation="tesseract_rotate",
                        bone="outer", radius=6, edges=True, sparks=6, out="auto_lit")
        assert lit["editor"]["emission"] and lit["editor"]["name"] == "auto_lit"
        assert auto.live("uv_check")["faces"] == lit["report"]["faces"]
        java = auto.call("model_read", source="java/model.json", auto_open=True)
        assert java["editor"]["format"] == "java_block"
    print("OK auto-open, tab reuse with unsaved edits, UV pack, export, animation, glow and Java")


def test_plugin_list(bb):
    before = bb.call("scene", detail="summary")
    installed = bb.call("plugin_list", scope="installed", query="blockbench_mcp")
    assert installed["source"] == "editor" and installed["instance"] == before["instance"]
    assert installed["total"] == 1
    item = installed["plugins"][0]
    assert item["id"] == "blockbench_mcp" and item["enabled"] and item["version"] == before["plugin"]
    after = bb.call("scene", detail="summary")
    assert before["project"] == after["project"]
    print("OK installed plugin list, version, enabled state and unchanged tab")


def test_measurements(bb):
    geodesic_shell(bb, radius=6, center=[0, 8, 0], strut=0.25, spin_period=4, spin_tilt=18,
            out="orbit_shield")
    bundle = dict(source="orbit_shield/model.geo.json", texture="orbit_shield/base.png",
                  emission="orbit_shield/emission.png", animations="orbit_shield/model.animation.json")
    check = bb.call("model_check", **bundle)
    assert check["ok"] and check["bones"] == 5 and check["cubes"] == 242
    state = bb.open_project(name="moving_shield", **bundle)
    bb.live("playback", animation="shield_spin", mode="seek", time=1.125)
    camera = dict(size=128, center=[0, 8, 0], span=18, pitch=18, yaw=150)
    original = bb.render(**camera)["png_base64"]
    points = [dict(position=[0, 8, 0]), dict(target="node_0"),
              dict(target="node_0", offset=[0.5, 0, 0]), dict(target="node_0", offset=[-0.5, 0, 0])]
    pairs = [dict(a=0, b=1, distance=6), dict(a=2, b=3, distance=0.43)]
    fast = tuple(map(int, state["plugin"].split("."))) >= (0, 12, 0)
    if fast:
        points.append(dict(target="shield_rotor"))
        pairs.append(dict(a=0, b=4))
        before = bb.live("scene", detail="summary")
        timing = before["timeline"]
        assert before["mode"] == "animate" and timing["animation"] == state["animations"][0]["id"]
        assert not timing["playing"] and timing["time"] == 1.125 and timing["active"] == [timing["animation"]]
    args = dict(animation="shield_spin", points=points, times=[0, 0.5, 2, 4], pairs=pairs)
    test = bb.live("pose_probe", **args)
    assert test["ok"] and test["mode"] == ("filtered" if fast else "scene")
    assert math.dist(test["samples"][0]["points"][1], test["samples"][3]["points"][1]) < 1e-6
    assert math.dist(test["samples"][0]["points"][1], test["samples"][1]["points"][1]) > 1
    miss = bb.live("pose_probe", **{**args, "pairs": [dict(a=0, b=1, distance=5)]}, samples=False)
    assert not miss["ok"] and not miss["samples"] and abs(miss["pairs"][0]["max_error"] - 1) < 1e-5
    rejected(lambda: bb.live("pose_probe", **{**args, "times": [5]}), "outside")
    assert bb.render(**camera)["png_base64"] == original
    settings = dict(animation="shield_spin", out="samples", times=[0, 0.3, 0.7],
                    camera_path=[{}, dict(yaw=36, pitch=32), dict(distance=72)], **camera)
    first = bb.live("render_frames", **settings)
    path = bb.workspace / first["frames"][1]
    reference = path.read_bytes()
    path.unlink()
    retry = bb.live("render_frames", **settings, resume=True)
    assert retry["captured"] == 1 and retry["reused"] == 2 and path.read_bytes() == reference
    if fast:
        assert bb.live("scene", detail="summary")["timeline"] == timing
    assert bb.render(**camera)["png_base64"] == original
    bb.live("playback", animation="shield_spin", mode="seek", time=0.3)
    bb.render("direct.png", **dict(camera, yaw=36, pitch=32))
    assert (bb.workspace / "direct.png").read_bytes() == reference
    assert bb.live("scene", detail="summary")["revision"] == state["revision"]
    print("OK shield measurements, resumed capture and restored timeline")


def main():
    if not os.getenv("BB_SOCKET"):
        raise SystemExit("Set BB_SOCKET to an isolated Blockbench test window socket first")
    with tempfile.TemporaryDirectory() as root:
        with Blockbench(workspace=root) as bb:
            assert bb.call("status")["connected"]
            test_plugin_list(bb)
            test_faces(bb)
            test_export(bb)
            test_rig(bb)
            test_glow(bb)
            test_java(bb)
            test_measurements(bb)
            test_auto_open(bb)


if __name__ == "__main__":
    main()
