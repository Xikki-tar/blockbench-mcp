import argparse
import json
import subprocess
import sys
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench, ROOT


def validate(params, required, fields):
    missing = set(required.split()) - params.keys()
    if missing:
        raise RuntimeError(f"Missing {', '.join(sorted(missing))}")
    types = {"out": str, "auto_open": bool, "instance": int}
    for kind, names in fields.items():
        types.update(dict.fromkeys(names.split(), kind))
    for name, value in params.items():
        kind = types.get(name)
        if kind is None:
            raise RuntimeError(f"Unknown parameter {name}")
        valid = type(value) is kind or (kind is float and type(value) is int)
        if not valid or (kind is str and not value.strip()) or (kind is int and value < 0):
            raise RuntimeError(f"Invalid {name}")


def generate(bb, effect, params):
    auto_open = params.pop("auto_open", bb.auto_open)
    instance = params.pop("instance", bb.instance)
    binary = ROOT / "target/release/examples/effects"
    if not binary.is_file():
        binary = ROOT / "bin/effects"
    if not binary.is_file():
        raise RuntimeError("Run cargo build --release --locked --example effects")
    result = subprocess.run(
        [binary, bb.workspace, effect], input=json.dumps(params, allow_nan=False),
        text=True, encoding="utf-8", capture_output=True
    )
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or f"{effect} failed")
    report = json.loads(result.stdout)
    if auto_open:
        options = {} if instance is None else {"instance": instance}
        opened = bb.call("model_read", source=report["files"][0], auto_open=True, **options)
        for key in ("auto_open", "editor"):
            if key in opened:
                report[key] = opened[key]
    return report


def run_script(generator):
    parser = argparse.ArgumentParser(description=generator.__name__)
    parser.add_argument("--workspace", type=Path)
    parser.add_argument("params", nargs="?", help="JSON object (default: stdin)")
    args = parser.parse_args()
    try:
        params = json.loads(args.params) if args.params is not None else json.load(sys.stdin)
        if not isinstance(params, dict):
            parser.error("Expected a JSON object")
        with Blockbench(workspace=args.workspace) as bb:
            print(json.dumps(generator(bb, **params), ensure_ascii=False))
    except (ValueError, RuntimeError, OSError) as error:
        parser.error(str(error))
