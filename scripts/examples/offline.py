import argparse
import base64
import json
import sys
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


def inspect_orbit(bb, folder, movie):
    status = bb.call("status")
    if "render_offline" not in status["offline"]:
        raise RuntimeError("Use blockbench_mcp 0.14.0 or later")
    if not folder.parts or folder.is_absolute() or ".." in folder.parts or (bb.workspace / folder).exists():
        raise ValueError("Choose a fresh relative directory")
    source = "copper_orbit/native/model.geo.json"
    clips = "copper_orbit/native/model.animation.json"
    atlas = "copper_orbit/native/texture.png"
    project = "copper_orbit/project/model.bbmodel"
    snapshot = str(folder / "snapshot")
    bb.call("model_snapshot", mode="create", out=snapshot, source=source,
            texture=atlas, animations=clips, project=project)
    verified = bb.call("model_snapshot", mode="verify", source=snapshot)
    view = dict(source=project, animation="orbit", size=384, samples=3, yaw=32, pitch=27, distance=62, span=24)
    frame = bb.call("render_offline", **view, time=0.5, out=str(folder / "before.png"), preview=False)
    pick = bb.call("uv_pick", **frame["view"], x=222, y=155, preview=True)
    hit = pick["hit"]
    if not hit:
        raise RuntimeError("Missing copper rivet")
    with (bb.workspace / folder / "pixel.png").open("xb") as file:
        file.write(base64.b64decode(pick["png_base64"]))
    x, y = hit["texel"]
    copy = str(folder / "highlight.png")
    edit = dict(op="pixel", x=x, y=y, color="fff5be")
    bb.call("texture", source=atlas, operations=[edit], out=copy, preview=False)
    bb.call("render_offline", **view, time=0.5, texture=copy, out=str(folder / "after.png"), preview=False)
    changes = bb.call("model_diff", source=source, target=source, texture=atlas, target_texture=copy)
    audit = bb.call("texture_audit", source=source, texture=copy, reference=atlas, limit=3)
    collision = bb.call("collision_check", source=source)
    motion = bb.call("motion_check", source=project, animation="orbit", samples=33, loop_tolerance=0.001,
                     points=[dict(bone="inner"), dict(bone="inner", cube=0)],
                     pairs=[dict(a=0, b=1, distance=5.629165)])
    result = dict(folder=str(bb.workspace / folder), snapshot=verified["ok"], hit=hit,
                  changed_pixels=audit["changes"]["used_pixels"], shared_faces=audit["changes"]["faces"],
                  changes=changes["counts"], collisions=collision["issue_count"], loop_error=motion["loop_error"])
    if movie:
        clip = bb.call("render_offline", **view, texture=copy, fps=25, format="mp4",
                       out=str(folder / "movie"), preview=False)
        result["video"] = clip["files"]
    return result


def main():
    parser = argparse.ArgumentParser(description="Inspect Copper Orbit with the editor closed")
    parser.add_argument("out", nargs="?", type=Path, default=Path("offline_orbit"))
    parser.add_argument("--movie", action="store_true", help="Also encode one full turn using FFmpeg")
    args = parser.parse_args()
    with Blockbench(auto_open=False) as bb:
        print(json.dumps(inspect_orbit(bb, args.out, args.movie), ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
