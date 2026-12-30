import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench, binary_path


class PluginTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.rev = "a" * 40
        self.head = "https://api.github.com/repos/JannisX11/blockbench-plugins/commits/master"
        self.raw = f"https://raw.githubusercontent.com/JannisX11/blockbench-plugins/{self.rev}"
        self.tree = f"https://api.github.com/repos/JannisX11/blockbench-plugins/git/trees/{self.rev}:plugins?recursive=1"
        self.requests = self.root / "requests"
        self.requests.touch()
        catalog = {
            "modern": {"title": "Modern Palette", "version": "1.1.1", "author": "Alex",
                       "tags": ["Pixel Art"], "min_version": "4.8.0", "max_version": "5.2.0",
                       "variant": "both", "dependencies": ["old"], "repository": "https://example.invalid"},
            "old": {"title": "Old Palette", "version": "1.0", "max_version": "4.9.0", "variant": "desktop"},
            "web_only": {"title": "Online Palette", "version": "2.0.0", "variant": "web"},
            "explicit": {"title": "Explicit", "version": "3.0.1", "new_repository_format": True},
            "moved": {"title": "Moved", "version": "1.2.3", "source_url": "https://example.invalid"},
            "missing": {"title": "Missing", "version": "1.0.0", "available": True},
            "../escape": {"title": "Ignored", "version": "2.0.0"},
        }
        entries = [{"type": "blob", "mode": "100644", "path": name} for name in (
            "modern/modern.js", "modern/about.md", "old.js", "explicit/explicit.js", "moved/moved.js"
        )]
        entries.append({"type": "blob", "mode": "120000", "path": "missing.js"})
        self.files = {
            self.head: self.rev,
            self.tree: json.dumps({"truncated": False, "tree": entries}),
            f"{self.raw}/plugins.json": json.dumps(catalog),
            f"{self.raw}/plugins/modern/modern.js": "fixture: modern",
            f"{self.raw}/plugins/old.js": "fixture: old",
            f"{self.raw}/plugins/explicit/explicit.js": "<html>error</html>",
        }
        (self.root / "responses.json").write_text(json.dumps(self.files))
        curl = self.root / "curl"
        curl.write_text(f"#!{sys.executable}\n" + r"""
import json
from pathlib import Path
import sys

root = Path(__file__).parent
url = sys.argv[sys.argv.index("--url") + 1]
assert sys.argv[1] == "-q"
assert sys.argv[sys.argv.index("--proto") + 1] == "=https"
assert "--location" not in sys.argv
with (root / "requests").open("a") as log:
    print(url, file=log)
data = json.loads((root / "responses.json").read_text())
sys.stdout.write(data[url] + "\n200")
""")
        curl.chmod(0o700)
        self.env = dict(os.environ, HOME=str(self.root), PATH=str(self.root), XDG_CONFIG_HOME=str(self.root))
        with patch.dict(os.environ, self.env):
            self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=True)
            self.bb.__enter__()
        self.addCleanup(self.bb.close)

    def test_catalog(self):
        page = self.bb.call("plugin_list", query="PALETTE", limit=1, blockbench_version="5.1.3")
        self.assertEqual((page["total"], len(page["plugins"]), page["next_offset"]), (3, 1, 1))
        more = self.bb.call("plugin_list", query="palette", offset=page["next_offset"])
        self.assertEqual(len(more["plugins"]), 2)
        self.assertIsNone(more["next_offset"])
        self.assertNotIn(page["plugins"][0]["id"], [entry["id"] for entry in more["plugins"]])
        selected = self.bb.call("plugin_list", query="palette", compatible_only=True, blockbench_version="5.1.3")
        self.assertEqual([item["id"] for item in selected["plugins"]], ["modern"])
        self.assertEqual(self.bb.call("plugin_list", query="alex piXel")["total"], 1)
        self.assertTrue(self.bb.call("plugin_info", id="modern", blockbench_version="5.2.0")["compatible"])
        self.assertFalse(self.bb.call("plugin_info", id="modern", blockbench_version="5.10.0")["compatible"])
        self.assertIsNone(self.bb.call("plugin_info", id="modern")["compatible"])
        self.assertEqual(self.requests.read_text().splitlines(), [self.head, f"{self.raw}/plugins.json", self.tree])
        self.bb.call("plugin_list", refresh=True)
        self.assertEqual(self.requests.read_text().splitlines().count(self.head), 2)
        with self.assertRaisesRegex(RuntimeError, "not listed"):
            self.bb.call("plugin_info", id="unknown")

    def test_availability(self):
        page = self.bb.call("plugin_list", query="missing")
        self.assertIs(page["plugins"][0]["available"], False)
        self.assertFalse(self.bb.call("plugin_info", id="missing")["available"])
        before = self.requests.read_text()
        with self.assertRaisesRegex(RuntimeError, "script is missing"):
            self.bb.call("plugin_download", id="missing")
        self.assertEqual(self.requests.read_text(), before)
        self.assertFalse((self.root / "plugins").exists())
        moved = self.bb.call("plugin_info", id="moved")
        self.assertTrue(moved["available"])
        self.assertEqual(moved["source_url"], f"{self.raw}/plugins/moved/moved.js")
        self.assertNotIn("about_url", moved)
        self.assertIn("about_url", self.bb.call("plugin_info", id="modern"))
        for data in ('{"truncated":true,"tree":[]}', "bad data"):
            self.files[self.tree] = data
            (self.root / "responses.json").write_text(json.dumps(self.files))
            info = self.bb.call("plugin_info", id="modern", refresh=True)
            self.assertIsNone(info["available"])
            self.assertEqual(info["source_url"], f"{self.raw}/plugins/modern/modern.js")
        result = self.bb.call("plugin_download", id="modern")
        self.assertIs(result["plugin"]["available"], True)

    def test_download(self):
        for plugin_id in ("modern", "old"):
            info = self.bb.call("plugin_info", id=plugin_id)
            downloaded = self.bb.call("plugin_download", id=plugin_id, version=info["version"],
                                      catalog_revision=info["catalog_revision"])
            self.assertFalse(downloaded["executed"])
            self.assertNotIn("auto_open", downloaded)
            script, meta = [self.root / name for name in downloaded["files"]]
            self.assertEqual(script.name, plugin_id + ".js")
            self.assertEqual(script.read_text(), self.files[info["source_url"]])
            self.assertEqual(json.loads(meta.read_text()), downloaded["plugin"])
            self.assertEqual(downloaded["plugin"]["sha256"], hashlib.sha256(script.read_bytes()).hexdigest())
            with self.assertRaisesRegex(RuntimeError, "already exists"):
                self.bb.call("plugin_download", id=plugin_id)
        for field in ("version", "catalog_revision"):
            with self.assertRaisesRegex(RuntimeError, "changed"):
                self.bb.call("plugin_download", id="modern", out="mismatch", **{field: "outdated"})
        self.assertFalse((self.root / "mismatch").exists())
        with self.assertRaisesRegex(RuntimeError, "JavaScript plugin"):
            self.bb.call("plugin_download", id="explicit")
        self.assertFalse((self.root / "plugins/explicit").exists())

    def test_reject_before_network(self):
        (self.root / "alias").symlink_to(self.root)
        for args in ({"id": "../escape"}, {"id": "bad.js"}, {"id": "https://example.invalid"},
                     {"id": "old", "out": "../outside"}, {"id": "old", "out": "alias/nested"},
                     {"id": "old", "url": "https://example.invalid"}):
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.bb.call("plugin_download", **args)
        for args in ({"limit": 0}, {"limit": 101}, {"query": "q" * 513}, {"blockbench_version": "bad"}):
            with self.subTest(args=args), self.assertRaises(RuntimeError):
                self.bb.call("plugin_list", **args)
        self.assertEqual(self.requests.read_text(), "")

    def test_local_plugins(self):
        folder = self.root / "Blockbench/plugins"
        folder.mkdir(parents=True)
        (folder / "test_plugin.js").write_text("local file")
        (folder / "icon.png").touch()
        (folder / "alias.js").symlink_to(folder / "test_plugin.js")
        args = [binary_path(), "--workspace", self.root, "call", "plugin_list", '{"scope":"installed"}']
        data = json.loads(subprocess.check_output(args, env=self.env, timeout=5))
        self.assertEqual((data["source"], data["total"]), ("profile", 1))
        self.assertEqual(data["plugins"][0]["id"], "test_plugin")
        self.assertIsNone(data["plugins"][0]["enabled"])
        self.assertEqual(self.requests.read_text(), "")
