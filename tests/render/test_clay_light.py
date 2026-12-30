import base64
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    Image = None

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from scripts.blockbench import Blockbench


@unittest.skipIf(Image is None, "Inspecting PNG pixels requires Pillow")
class ClayLightTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
        self.assertFalse(self.bb.call("status")["connected"])
        self.view = dict(source="model.json", center=[8, 8, 8], span=20, size=200,
                         background="000000", clay="c8c8c8")
        self.base = {"from": [0, 0, 4], "to": [16, 16, 8]}
        self.plate = {"from": [5, 5, 8], "to": [11, 11, 10]}

    def render(self, elements, **options):
        (self.root / "model.json").write_text(json.dumps(dict(elements=elements)))
        report = self.bb.call("render_offline", **(self.view | options))
        data = io.BytesIO(base64.b64decode(report["png_base64"]))
        with Image.open(data) as image:
            return image.convert("RGB")

    def test_frontal_contact(self):
        first = self.render([self.base, self.plate])
        self.assertEqual(first.getpixel((0, 0)), (0, 0, 0))
        self.assertEqual(first.getpixel((100, 100)), (166, 166, 166))
        self.assertEqual(first.getpixel((30, 30)), first.getpixel((100, 100)))
        ramp = [first.getpixel((x, 100))[0] for x in range(50, 70)]
        self.assertEqual(ramp, sorted(ramp, reverse=True))
        self.assertGreater(ramp[0] - ramp[-1], 28)
        self.assertGreater(len(set(ramp)), 9)
        self.assertEqual([first.getpixel((69, y)) for y in range(88, 106)],
                         [first.getpixel((69, 100))] * 18)
        for samples in (1, 2, 3):
            with self.subTest(samples=samples):
                again = self.render([self.plate, self.base], samples=samples)
                self.assertEqual(first.tobytes(), again.tobytes())

    def test_scale_and_bands(self):
        values = []
        for size in (100, 200, 300):
            image = self.render([self.base, self.plate], size=size)
            start = size * 35 // 100
            values.append(image.getpixel((start - 1 - size // 50, size // 2)))
            self.assertEqual(image.getpixel((start - 1, size // 2)), image.getpixel((size // 2, start - 1)))
        self.assertEqual(len(set(values)), 1)
        plate = {"from": [5, 5, 8], "to": [11, 10.1, 10]}
        image = self.render([self.base, plate], size=219, samples=2)
        profile = [image.getpixel((109, y))[0] for y in range(72, 86)]
        self.assertEqual(profile, sorted(profile, reverse=True))
        self.assertGreater(profile[0] - profile[-1], 12)

    def test_coplanar_seam(self):
        halves = [dict(self.base, to=[8, 16, 8]), {"from": [8, 0, 4], "to": [16, 16, 8]}]
        settings = dict(size=128, samples=2, yaw=29, pitch=18, distance=52)
        self.assertEqual(self.render([self.base], **settings).tobytes(),
                         self.render(halves, **settings).tobytes())
        raised = {"from": [8.2, 5, 8], "to": [12, 11, 10]}
        self.assertEqual(self.render([self.base, raised]).tobytes(),
                         self.render(halves + [raised]).tobytes())

    def test_oblique_front(self):
        diamond = dict(self.plate, rotation=dict(axis="z", angle=45, origin=[8, 8, 9]))
        for options in [dict(yaw=25, pitch=14), dict(yaw=30, pitch=18, distance=45)]:
            image = self.render([diamond], size=135, **options)
            colors = {color for _, color in image.getcolors()}
            self.assertEqual(colors, {(0, 0, 0), (166, 166, 166), (119, 119, 119)})
        rotated = self.render([self.base, diamond], size=187, samples=3, yaw=15, pitch=8, distance=52)
        repeat = self.render([self.base, diamond], size=187, samples=3, yaw=15, pitch=8, distance=52)
        self.assertEqual(rotated.tobytes(), repeat.tobytes())

    def test_texture_and_glass(self):
        for name, color in [("red", (255, 0, 0, 255)), ("glass", (255, 0, 0, 128))]:
            Image.new("RGBA", (16, 16), color).save(self.root / f"{name}.png")
        mapping = dict(south=dict(texture="#0", uv=[0, 0, 16, 16]))
        textured = dict(self.plate, faces=mapping)
        opaque = self.render([self.base, textured], texture="red.png")
        self.assertEqual(opaque.getpixel((100, 100)), (212, 0, 0))
        self.assertLess(opaque.getpixel((69, 100))[0], 150)
        clear = self.render([self.base, textured], texture="glass.png")
        self.assertEqual(clear.getpixel((69, 100)), (166, 166, 166))
        self.assertEqual(clear.getpixel((100, 100)), (189, 83, 83))
        mapped = self.render([dict(self.base, faces=mapping), self.plate], texture="red.png")
        self.assertEqual(mapped.getpixel((69, 100)), (212, 0, 0))
        flat = self.render([dict(self.base, shade=False), self.plate])
        self.assertEqual(flat.getpixel((69, 100)), (200, 200, 200))

    def test_atlas_only(self):
        Image.new("RGBA", (16, 16), (39, 171, 75, 255)).save(self.root / "skin.png")
        mapping = dict(south=dict(texture="#0", uv=[0, 0, 16, 16]))
        cubes = [dict(item, faces=mapping) for item in (self.base, self.plate)]
        mixed = self.render(cubes, texture="skin.png", samples=2)
        self.view.pop("clay")
        plain = self.render(cubes, texture="skin.png", samples=2)
        self.assertEqual(mixed.tobytes(), plain.tobytes())
