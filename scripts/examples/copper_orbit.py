import argparse
import json
import sys
from itertools import product
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


SIDES = ("west", "east", "down", "up", "north", "south")
CENTER = [0, 8, 0]
PALETTE = {
    "k": "171725", "s": "2a2a3c", "m": "494960", "l": "706e83",
    "a": "753631", "c": "b6502e", "o": "ec803d", "g": "ffc268",
    "d": "19354a", "t": "166577", "b": "24b6bc", "i": "6af6dc",
    "w": "ecfff1", "v": "507f9c"
}
TILES = {
    "frame": (1, 1, ["asmlmmsskkkkssmmlmsa", "cosssmmmlvvlmmmsssoc",
                      "asmlmmsskkkkssmmlmsa"]),
    "rivet": (25, 1, ["acca", "cggc", "cggc", "acca"]),
    "orbit": (1, 7, ["tbbiiiibbt", "tbbiiiibbt"]),
    "bead": (25, 7, ["tbt", "bwb", "tbt"]),
    "gem": (1, 12, ["ddddddd", "dtbibtd", "dbgtgbd", "ditwtid", "dbgtgbd", "dtbibtd", "ddddddd"])
}


def texture_ops():
    for x, y, rows in TILES.values():
        yield {"op": "stamp", "x": x, "y": y, "rows": rows, "palette": PALETTE}


def tile_faces(tile, axis=None):
    x, y, rows = TILES[tile]
    uv = [x, y, x + len(rows[0]), y + len(rows)]
    faces = {}
    for index, name in enumerate(SIDES):
        normal = index // 2
        if normal == axis:
            faces[name] = None
        elif axis == 1 or (axis == 2 and normal == 1):
            faces[name] = {"uv": uv, "rotation": 90}
        else:
            faces[name] = uv
    return faces


def block(add, group, name, center, size, tile, axis=None):
    lower = [c - s / 2 for c, s in zip(center, size)]
    upper = [c + s / 2 for c, s in zip(center, size)]
    add({"op": "cube", "parent": group, "name": name, "from": lower, "to": upper,
         "origin": center, "faces": tile_faces(tile, axis)})


def frame(add, group, radius, width, joint, rails, nodes, tilt):
    add({"op": "group", "name": group, "origin": CENTER, "rotation": [0, 0, tilt]})
    for index, signs in enumerate(product((-1, 1), repeat=3)):
        center = [c + radius * sign for c, sign in zip(CENTER, signs)]
        block(add, group, f"{nodes}_{index}", center, [joint] * 3, nodes)
    for axis in range(3):
        others = [i for i in range(3) if i != axis]
        for index, signs in enumerate(product((-1, 1), repeat=2)):
            center = CENTER.copy()
            size = [width] * 3
            size[axis] = 2 * radius - joint
            for i, sign in zip(others, signs):
                center[i] += radius * sign
            block(add, group, f"{rails}_{axis}_{index}", center, size, rails, axis)


def build(bb):
    bb.open_project(name="copper_orbit", format="geckolib", width=32, height=32, background="00000000")
    bb.paint(texture_ops())
    with bb.batch("Copper orbit") as add:
        frame(add, "outer", 6, 1.5, 2, "frame", "rivet", 0)
        frame(add, "inner", 3.25, 1, 1.5, "orbit", "bead", 22.5)
        add({"op": "group", "name": "heart", "origin": CENTER, "rotation": [0, 0, 45]})
        block(add, "heart", "stone", CENTER, [3.5] * 3, "gem")
        rotation = {f"{t}.0": {"vector": [0, 90 * t, 0]} for t in range(5)}
        add({"op": "animation", "name": "orbit", "clip": {
            "animation_length": 4, "loop": True, "bones": {"inner": {"rotation": rotation}}
        }})
    return bb.live("uv_check")


def main():
    parser = argparse.ArgumentParser(description="Собрать и экспортировать модель в новой вкладке Blockbench")
    parser.add_argument("out", nargs="?", default="demo", help="Новая подпапка внутри workspace")
    parser.add_argument("--instance", type=int)
    args = parser.parse_args()
    folder = Path(args.out)
    with Blockbench(instance=args.instance) as bb:
        if not folder.parts or folder.is_absolute() or ".." in folder.parts or (bb.workspace / folder).exists():
            parser.error("Нужна новая относительная папка")
        audit = build(bb)
        if any(audit[key] for key in ("stretched", "degenerate", "out_of_bounds")):
            raise RuntimeError(audit)
        bb.render(str(folder / "preview.png"), size=512, yaw=30, pitch=19)
        bb.live("playback", mode="seek", animation="orbit", time=0.5)
        try:
            bb.render(str(folder / "motion.png"), size=512, yaw=30, pitch=19)
        finally:
            bb.live("playback", mode="stop")
        bb.export(str(folder / "native"))
        bb.export(str(folder / "project"), "bbmodel")
        print(json.dumps({"out": str(bb.workspace / folder), "audit": audit}, indent=2))


if __name__ == "__main__":
    main()
