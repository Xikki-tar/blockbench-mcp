import json
import os
import subprocess
from contextlib import contextmanager
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def binary_path():
    if os.getenv("BB_BIN"):
        return Path(os.environ["BB_BIN"]).resolve()
    for folder in ("target/release", "bin", "target/debug"):
        path = ROOT / folder / "blockbench_mcp"
        if path.is_file():
            return path
    raise FileNotFoundError("Run cargo build --release --locked or set BB_BIN")


class Blockbench:
    def __init__(self, workspace=None, socket=None, instance=None, converter=None, auto_open=False):
        root = workspace or os.getenv("BB_WORKSPACE") or ROOT / "workspace"
        self.workspace = Path(root).resolve(strict=True)
        self.socket = socket or os.getenv("BB_SOCKET")
        self.converter = converter or os.getenv("BB_CONVERTER")
        if not isinstance(auto_open, bool):
            raise TypeError("auto_open must be a boolean")
        self.auto_open = auto_open
        self.instance = instance
        self.project = None
        self.revision = None
        self.process = None
        self.sequence = 0

    def __enter__(self):
        if self.process is not None:
            raise RuntimeError("Client already running")
        command = [binary_path(), "--workspace", self.workspace]
        if self.auto_open:
            command.append("--auto-open")
        if self.converter:
            command.extend(["--converter", Path(self.converter).resolve()])
        if self.socket:
            command.extend(["--socket", self.socket])
        self.process = subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8", bufsize=1
        )
        self.project = self.revision = None
        try:
            self.request("initialize", {
                "protocolVersion": "2025-11-25",
                "clientInfo": {"name": "blockbench_python", "version": "0.21.1"},
                "capabilities": {}
            })
            self.request("notifications/initialized", {}, notify=True)
            return self
        except BaseException:
            self.close()
            raise

    def __exit__(self, exc_type, exc_value, traceback):
        self.close()

    def close(self):
        process = self.process
        self.process = None
        if process is None:
            return
        try:
            process.stdin.close()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        finally:
            process.stdout.close()

    def request(self, method, params, notify=False):
        if self.process is None:
            raise RuntimeError("Use with Blockbench() as bb")
        payload = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notify:
            self.sequence += 1
            payload["id"] = self.sequence
        line = json.dumps(payload, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()
        if notify:
            return
        data = self.process.stdout.readline()
        if not data:
            raise RuntimeError("Server closed the connection")
        reply = json.loads(data)
        if reply.get("id") != self.sequence or reply.get("jsonrpc") != "2.0":
            raise RuntimeError("Unexpected response from server")
        if "error" in reply:
            raise RuntimeError(reply["error"]["message"])
        return reply["result"]

    def call(self, tool, **params):
        if self.instance is not None and tool in (
            "model_read", "model_save", "mesh_build", "project_copy", "uv_pack", "export",
            "plugin_list", "plugin_info", "plugin_download"
        ):
            params.setdefault("instance", self.instance)
        result = self.request("tools/call", {"name": tool, "arguments": params})
        text = result["content"][0]["text"]
        if result.get("isError"):
            raise RuntimeError(text)
        value = json.loads(text)
        opening = value.get("auto_open")
        if isinstance(opening, dict):
            if opening["status"] in ("opened", "reused"):
                self.bind(value["editor"])
            elif opening["status"] in ("failed", "launched"):
                self.project = self.revision = None
        for part in result["content"][1:]:
            if part["type"] == "image" and part["mimeType"] == "image/png":
                value["png_base64"] = part["data"]
        return value

    def bind(self, state):
        if not state.get("project"):
            raise RuntimeError("Open a model in Blockbench first")
        self.instance = state["instance"]
        self.project = state["project"]
        self.revision = state["revision"]
        return state

    def open_project(self, **params):
        if self.instance is not None:
            params.setdefault("instance", self.instance)
        return self.bind(self.call("project_open", **params))

    def attach(self, instance=None):
        chosen = self.instance if instance is None else instance
        target = {} if chosen is None else {"instance": chosen}
        return self.bind(self.call("scene", detail="summary", **target))

    def live(self, tool, **params):
        if self.project is None:
            raise RuntimeError("First call open_project() or attach()")
        if {"instance", "project", "revision"}.intersection(params):
            raise ValueError("Use call() for an explicit project or revision")
        params.update(instance=self.instance, project=self.project)
        if tool != "scene":
            params["revision"] = self.revision
        result = self.call(tool, **params)
        state = result.get("editor", result)
        if state.get("project") == self.project and "revision" in state:
            self.revision = state["revision"]
        return result

    @contextmanager
    def batch(self, label="Python"):
        operations = []
        yield operations.append
        if operations:
            self.live("edit", label=label, operations=operations)

    def paint(self, operations, **params):
        params.setdefault("preview", False)
        return self.live("texture", operations=list(operations), **params)

    def render(self, out=None, **params):
        if out is not None:
            params["out"] = out
        return self.live("render", **params)

    def render_animation(self, animation, out, **params):
        params.setdefault("preview", False)
        return self.live("render_animation", animation=animation, out=out, **params)

    def export(self, out, file_format="native", *, auto_open=False):
        return self.live("export", out=out, format=file_format, auto_open=auto_open)
