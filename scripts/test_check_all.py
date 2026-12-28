"""Tests for check_all.py, the script Orca runs."""
import unittest
from unittest import mock

import check_all
from gcode_fixtures import CheckCase, text_of

COLLISION = "check_toolchange_collision.py"
WASTE = "check_support_waste.py"


def as_sliced(change_height, support_feature="Support interface"):
    """A short print with one tool change, written the way the U1's slicer writes it."""
    return text_of(
        "; HEADER_BLOCK_START", "; filament_density: 1.24,1.3", "; HEADER_BLOCK_END",
        ";TYPE:Custom", "T0", "G90", "M83",
        ";TYPE:Prime tower", "; WIPE_TOWER_START", "G1 Z1.04", "G1 X50 Y216.75 F30000",
        "G1  X66 Y216.750  E80", "G1  Y232.000  E80", "; WIPE_TOWER_END",
        "; print_sequence by layer",
        ";TYPE:Outer wall", "G1 Z2.6", "G1 X123.063 Y131.035", "G1 X130 Y131 E50",
        ";TYPE:Prime tower", "; CP TOOLCHANGE START", "; CP TOOLCHANGE UNLOAD",
        "G1  Y232.000  E1.6412", ";WIPE_START", "G1 X66 Y230 E-.29205", ";WIPE_END",
        "M104 S80 T1 ; set nozzle temperature ;cooldown",
        "G91", f"G1 Z{change_height - 2.6!r} F600", "G90", "T1",
        "; CP TOOLCHANGE WIPE", "G1  Y232.250  E0.7938 F1782", "; WIPE_TOWER_END",
        "; CP TOOLCHANGE END",
        f";TYPE:{support_feature}", "G1 X123 Y140", "G1 X140 Y140 E90",
        "; filament_density = 1.24,1.3", "; filament_diameter = 1.75,1.75",
        "; filament_is_support = 0,1", "; prime_volume = 40",
        "; print_sequence = by layer", "; wipe_tower_no_sparse_layers = 0")


GOOD = as_sliced(change_height=4.1)
LOW_CHANGE = as_sliced(change_height=1.0)
BAD_SUPPORT = as_sliced(change_height=4.1, support_feature="Sparse infill")
BOTH_BAD = as_sliced(change_height=1.0, support_feature="Sparse infill")


class AsOrcaRunsIt(CheckCase):
    def check(self, text, *options):
        return self.run_script("check_all.py", "--no-popup", *options, self.write(text))

    def test_clean_file(self):
        code, output = self.check(GOOD)
        self.assertEqual(code, 0, output)
        self.assertIn("Collision check passed (1 tool changes checked)", output)
        self.assertIn("Support filament check passed", output)

    def test_one_failing_check_fails_the_export(self):
        for name, text in (("collision", LOW_CHANGE), ("waste", BAD_SUPPORT)):
            with self.subTest(name):
                self.assertEqual(self.check(text)[0], 1)

    def test_both_checks_report(self):
        code, output = self.check(BOTH_BAD)
        self.assertEqual(code, 1)
        self.assertIn("DO NOT PRINT", output)
        self.assertIn("WRONG PLACE", output)

    def test_unverifiable_files(self):
        self.assertEqual(self.check("")[0], 2)
        code, _ = self.run_script("check_all.py", "--no-popup",
                                  str(self.folder / "missing.gcode"))
        self.assertEqual(code, 2)

    def test_waste_options_reach_the_waste_check(self):
        # Toolhead 1 prints the outer wall, and unloads in the tower before the change.
        code, output = self.check(GOOD, "--support-tool", "1", "--max-purge", "0")
        self.assertEqual(code, 1, output)
        self.assertIn("limit 0 g", output)

    def test_no_file_given(self):
        code, output = self.run_script("check_all.py")
        self.assertEqual(code, 2)
        self.assertIn("Usage", output)


class Chaining(CheckCase):
    """The checks are replaced here, so nothing is started."""

    def chain(self, codes, *args):
        results = [mock.Mock(returncode=code) for code in codes]
        with mock.patch.object(check_all.subprocess, "run", side_effect=results) as run:
            code, _ = self.run_main(check_all, *args)
        commands = [call.args[0][1:] for call in run.call_args_list]
        return code, {command[0].replace("\\", "/").rsplit("/", 1)[1]: command[1:]
                      for command in commands}

    def test_first_failure_is_the_exit_code(self):
        for codes, expected in (((0, 0), 0), ((1, 0), 1), ((0, 1), 1), ((2, 0), 2),
                                ((0, 2), 2), ((2, 1), 2), ((1, 2), 1)):
            with self.subTest(codes=codes):
                code, commands = self.chain(codes, "a.gcode")
                self.assertEqual(code, expected)
                self.assertEqual(list(commands), [COLLISION, WASTE])

    def test_no_popup_reaches_both_checks(self):
        _, commands = self.chain((0, 0), "--no-popup", "a.gcode")
        self.assertEqual(commands, {COLLISION: ["--no-popup", "a.gcode"],
                                    WASTE: ["--no-popup", "a.gcode"]})

    def test_waste_options_reach_only_the_waste_check(self):
        options = ["--max-purge", "3", "--support-tool", "2"]
        _, commands = self.chain((0, 0), *options, "a.gcode")
        self.assertEqual(commands, {COLLISION: ["a.gcode"], WASTE: [*options, "a.gcode"]})


if __name__ == "__main__":
    unittest.main()
