#!/usr/bin/env python3
"""Tests of scripts/coverage. Needs llvm-profdata, as it does; CI's coverage job runs them."""

import contextlib
import importlib.machinery
import importlib.util
import io
import pathlib
import struct
import subprocess
import tempfile
import unittest

loader = importlib.machinery.SourceFileLoader("coverage_script", str(pathlib.Path(__file__).with_name("coverage")))
loader.path_stats = lambda path: (_ for _ in ()).throw(OSError())  # no __pycache__ beside it
coverage = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
loader.exec_module(coverage)

# What a program killed as it starts leaves behind: a raw profile's header, which
# counts 3003 functions, with none of them after it. Taken from a real one.
CUT_OFF = struct.pack(
    "<17Q",
    0xff6c70726f667281, 0xb, 0x20, 0xbbb, 0, 0x232c, 0,
    0, 0, 0, 0, 0, 0x1c49, 0xfffffffffffee6a0, 0, 0, 0,
)
# One function that ran 5 times, in the text form llvm-profdata also reads.
GOOD = b"main\n0\n1\n5\n"


class Merge(unittest.TestCase):
    def setUp(self):
        self.profdata = coverage.llvm_tool("llvm-profdata")
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        self.merged = self.dir / "merged.profdata"

    def merge(self, **files):
        for name, data in files.items():
            (self.dir / f"{name}.profraw").write_bytes(data)
        with contextlib.redirect_stderr(io.StringIO()):
            return coverage.merge(self.profdata, self.dir, self.merged)

    def test_a_corrupt_file_is_named_and_the_rest_are_merged(self):
        self.assertEqual(self.merge(bad=CUT_OFF, good=GOOD), ["bad.profraw"])
        shown = subprocess.check_output([self.profdata, "show", "--all-functions", "--counts", self.merged], text=True)
        self.assertIn("Function count: 5", shown)

    def test_good_files_are_all_merged(self):
        self.assertEqual(self.merge(one=GOOD, two=GOOD), [])

    def test_nothing_readable_is_an_error(self):
        with self.assertRaises(SystemExit):
            self.merge(bad=CUT_OFF)


if __name__ == "__main__":
    unittest.main()
