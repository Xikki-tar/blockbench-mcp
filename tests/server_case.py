import tempfile
import unittest
from pathlib import Path

from scripts.blockbench import Blockbench


class ServerCase(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.bb = Blockbench(self.root, self.root / "missing.sock")
        self.bb.__enter__()
        self.addCleanup(self.bb.close)
