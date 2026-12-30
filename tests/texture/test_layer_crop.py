import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


class LayerCropTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock", auto_open=False)
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertFalse(self.bb.call("status")["connected"])
        self.palette = dict(r="ff0000", g="00ff00", b="0000ff", w="ffffff", t="deadbe00", p="12345680")
        stamp = dict(op="stamp", x=0, y=0, rows=["rrrr", "rgtb", "rpbw", "rwrp"], palette=self.palette)
        self.bb.call("texture", width=4, height=4, operations=[stamp], out="square.png", preview=False)
        self.layer = dict(source="square.png", x=0, y=0)

    def test_portrait_crop(self):
        layers = [dict(self.layer, x=1, y=1, crop=[1, 1, 2, 3]),
                  dict(self.layer, x=2, y=2, crop=[3, 0, 1, 1])]
        edit = dict(op="pixel", x=0, y=3, color=self.palette["g"])
        self.bb.call("texture", width=3, height=4, layers=layers, operations=[edit], background="ffffff",
                     out="portrait.png", preview=False)
        actual = self.bb.call("texture", source="portrait.png")
        stamp = dict(op="stamp", x=0, y=0, palette=self.palette, rows=["www", "wgt", "wpr", "gwr"])
        expected = self.bb.call("texture", width=3, height=4, operations=[stamp])
        self.assertEqual(actual["png_base64"], expected["png_base64"])

    def test_full_and_partial_layers(self):
        layers = [self.layer, dict(self.layer, crop=[3, 3, 1, 1])]
        actual = self.bb.call("texture", width=4, height=4, layers=layers)
        edit = dict(op="pixel", x=0, y=0, color=self.palette["p"])
        expected = self.bb.call("texture", width=4, height=4, layers=[dict(self.layer, crop=[0, 0, 4, 4])],
                                operations=[edit])
        self.assertEqual(actual["png_base64"], expected["png_base64"])
        self.assertEqual(self.bb.call("texture", width=4, height=4, layers=[self.layer])["png_base64"],
                         self.bb.call("texture", source="square.png")["png_base64"])

    def test_invalid_layers(self):
        crops = [None, "0,0,1,1", {}, [], [0, 0, 1], [0, 0, 1, 1, 1], [1, 1, 0, 1], [0, 0, 1, 0],
                 [False, 0, 1, 1], [0, 0, 1.5, 1], [0, -1, 1, 1], [3, 2, 2, 1], [0, 3, 1, 2],
                 [2**32-1, 0, 1, 1], [0, 1, 1, 2**32-1], [2**32, 0, 1, 1], [0, 0, 2**64-1, 1]]
        layers = [dict(self.layer, crop=crop) for crop in crops]
        layers += [dict(self.layer, unknown=0), dict(self.layer, crop=[0, 0, 1, 1], scale=2),
                   dict(self.layer, x=3, crop=[0, 0, 2, 1]), dict(self.layer, y=3, crop=[0, 0, 1, 2]),
                   dict(self.layer, x=2**32-1, crop=[0, 0, 1, 1])]
        for layer in layers:
            with self.subTest(layer=layer), self.assertRaises(RuntimeError):
                self.bb.call("texture", width=4, height=4, layers=[self.layer, layer], out="bad.png")
            self.assertFalse((self.root / "bad.png").exists())

    def test_source_budget(self):
        self.bb.call("texture", width=2048, height=2048, background="00ff00", out="large.png", preview=False)
        layer = dict(source="large.png", x=0, y=0, crop=[2047, 2047, 1, 1])
        actual = self.bb.call("texture", width=1, height=1, layers=[layer] * 4)
        expected = self.bb.call("texture", width=1, height=1, background="00ff00", out="single.png")
        self.assertEqual(actual["png_base64"], expected["png_base64"])
        with self.assertRaisesRegex(RuntimeError, "Too many source pixels"):
            self.bb.call("texture", width=1, height=1, layers=[layer] * 4 + [dict(self.layer, source="single.png")])


if __name__ == "__main__":
    unittest.main()
