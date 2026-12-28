"""Shared by the check script tests: made-up G-code, and ways to run a check without a window."""
import contextlib
import ctypes
import io
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
WINDOW_ASKED = 97            # exit code of a script run that tried to open a window

# Python imports sitecustomize at start-up, so this also reaches the scripts check_all.py starts.
NO_WINDOW = f"""import ctypes, sys
def refuse(*args):
    print("A WINDOW WAS ASKED FOR", file=sys.stderr)
    raise SystemExit({WINDOW_ASKED})
if sys.platform == "win32":
    ctypes.windll.user32.MessageBoxW = refuse
"""


def lines_of(part):
    """The lines in a line, or in a list of lines and lists."""
    if isinstance(part, str):
        return [part]
    return [line for inner in part for line in lines_of(inner)]


def text_of(*parts):
    """Join lines and lists of lines into one G-code file."""
    return "".join(line + "\n" for line in lines_of(parts))


class CheckCase(unittest.TestCase):
    """A test with a temporary folder, in which no window can open."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        if sys.platform == "win32":
            patch = mock.patch.object(ctypes.windll.user32, "MessageBoxW",
                                      side_effect=AssertionError("a window was asked for"))
            patch.start()
            self.addCleanup(patch.stop)

    def write(self, text, name="print.gcode"):
        path = self.folder / name
        path.write_text(text, encoding="utf-8")
        return str(path)

    def run_main(self, module, *args):
        """Run a script's main() here. Returns the exit code and everything it printed."""
        printed = io.StringIO()
        with mock.patch.object(sys, "argv", [module.__name__, *args]), \
                contextlib.redirect_stdout(printed), contextlib.redirect_stderr(printed):
            code = module.main()
        return code, printed.getvalue()

    def run_script(self, script, *args):
        """Run a script as Orca does, in its own process. Returns the exit code and output."""
        (self.folder / "sitecustomize.py").write_text(NO_WINDOW, encoding="utf-8")
        environment = dict(os.environ, PYTHONPATH=str(self.folder), PYTHONIOENCODING="utf-8",
                           PYTHONDONTWRITEBYTECODE="1")
        done = subprocess.run([sys.executable, str(HERE / script), *args], env=environment,
                              capture_output=True, encoding="utf-8", errors="replace", timeout=60)
        self.assertNotEqual(done.returncode, WINDOW_ASKED, "a window was asked for")
        return done.returncode, done.stdout + done.stderr
