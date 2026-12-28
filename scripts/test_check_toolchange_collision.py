"""Tests for check_toolchange_collision.py."""
import math
import unittest

import check_toolchange_collision as check
from gcode_fixtures import CheckCase, text_of

CLEARANCE = 0.5          # the --min-clearance default; the script has no constant for it
TOP = 10.0               # height of the model in these prints, mm
SAFE = TOP + 1.5         # the lift the U1 makes before a tool change
LOW = TOP - 5.0          # well below the model
TOWER = (10.0, 10.0, 30.0, 30.0)     # xmin, ymin, xmax, ymax
AT_TOWER = (20.0, 20.0)
AWAY = (100.0, 100.0)


def travel(x, y):
    return f"G1 X{x!r} Y{y!r} F30000"


def height(z):
    return f"G1 Z{z!r} F600"


def tower_layer(z, kind="Prime tower"):
    x0, y0, x1, y1 = TOWER
    return [f";TYPE:{kind}", height(z), travel(x0, y0),
            f"G1 X{x1!r} Y{y0!r} E1", f"G1 X{x1!r} Y{y1!r} E1", f"G1 X{x0!r} Y{y1!r} E1"]


def model_layer(z, kind="Outer wall"):
    x, y = AWAY
    return [f";TYPE:{kind}", height(z), travel(x, y), f"G1 X{x + 10!r} Y{y!r} E.5"]


def printed_model():
    """A start-up tool, the first tower layer, then the model up to TOP."""
    return ["M83", "T0", tower_layer(0.2), model_layer(TOP)]


def change_at(z):
    """A print whose only tool change happens with the nozzle at z."""
    return text_of(printed_model(), height(z), "T1")


def leave_tower(z, start=AT_TOWER, end=AWAY):
    """A print that goes from `start` to `end` with the nozzle at z, next to a finished model."""
    return text_of(printed_model(), height(SAFE), travel(*start), height(z), travel(*end))


class CollisionCase(CheckCase):
    def analyse(self, text, clearance=CLEARANCE):
        return check.analyse(self.write(text), clearance)

    def problems(self, text, clearance=CLEARANCE):
        return [problem[0] for problem in self.analyse(text, clearance)[0]]

    def run_check(self, text, *args):
        return self.run_main(check, "--no-popup", *args, self.write(text))


class ToolChange(CollisionCase):
    def test_clean_file_passes(self):
        code, output = self.run_check(change_at(SAFE))
        self.assertEqual(code, 0)
        self.assertIn("Collision check passed (1 tool changes checked)", output)

    def test_change_below_the_model_is_blocked(self):
        code, output = self.run_check(change_at(LOW))
        self.assertEqual(code, 1)
        self.assertIn("DO NOT PRINT", output)
        self.assertIn("tool change", output)

    def test_clearance_limit(self):
        limit = TOP + CLEARANCE
        self.assertEqual(self.problems(change_at(limit)), [])
        self.assertEqual(self.problems(change_at(math.nextafter(limit, math.inf))), [])
        self.assertEqual(self.problems(change_at(math.nextafter(limit, 0))), ["tool change"])

    def test_clearance_default_and_given(self):
        just_under = change_at(math.nextafter(TOP + CLEARANCE, 0))
        self.assertEqual(self.run_check(just_under)[0], 1)
        self.assertEqual(self.run_check(change_at(TOP + CLEARANCE))[0], 0)
        self.assertEqual(self.run_check(change_at(TOP + 2.0), "--min-clearance", "2.0")[0], 0)
        self.assertEqual(self.run_check(change_at(TOP + 2.0), "--min-clearance", "2.5")[0], 1)

    def test_lift_in_relative_mode_counts(self):
        def lifted(lift):
            return text_of(printed_model(), "G91", f"G1 Z{lift} F600", "G90", "T1")
        self.assertEqual(self.problems(lifted(1.5)), [])
        self.assertEqual(self.problems(lifted(0.25)), ["tool change"])

    def test_no_tool_changes_at_all(self):
        problems, changes, _, _ = self.analyse(text_of("M83", model_layer(TOP), height(LOW)))
        self.assertEqual((problems, changes), ([], 0))

    def test_same_tool_again_is_not_a_change(self):
        problems, changes, _, _ = self.analyse(text_of(printed_model(), height(LOW), "T0"))
        self.assertEqual((problems, changes), ([], 0))

    def test_first_tool_of_the_file_is_not_a_change(self):
        text = text_of("M83", model_layer(TOP), height(LOW), "T1")
        self.assertEqual(self.analyse(text)[1], 0)

    def test_change_before_anything_is_printed_passes(self):
        self.assertEqual(self.problems(text_of("M83", "T0", height(0.0), "T1", model_layer(TOP))), [])

    def test_tool_number_on_a_temperature_line_is_not_a_change(self):
        text = text_of(printed_model(), height(LOW), "M104 S80 T1 ; cooldown")
        self.assertEqual(self.analyse(text)[1], 0)

    def test_tool_command_with_a_comment_counts(self):
        text = text_of(printed_model(), height(LOW), "T1 ; change")
        self.assertEqual(self.problems(text), ["tool change"])


class ModelTop(CollisionCase):
    def change_after(self, *printed):
        return text_of("M83", "T0", *printed, height(5.0), "T1", model_layer(1.0))

    def test_supports_count_as_the_print(self):
        for kind in ("Support", "Support interface", "Support transition", "Brim", "Ironing"):
            with self.subTest(kind):
                self.assertEqual(self.problems(self.change_after(model_layer(TOP, kind))),
                                 ["tool change"])

    def test_priming_and_tower_do_not_count_as_the_print(self):
        for printed in (model_layer(TOP, "Custom"), tower_layer(TOP),
                        tower_layer(TOP, "Wipe tower")):
            with self.subTest(printed[0]):
                self.assertEqual(self.problems(self.change_after(model_layer(1.0), printed)), [])

    def test_arcs_count_as_printing(self):
        for command in ("G2", "G3"):
            with self.subTest(command):
                arc = [";TYPE:Outer wall", height(TOP), f"{command} X50 Y50 I5 J5 E1"]
                self.assertEqual(self.problems(self.change_after(arc)), ["tool change"])


class TravelFromTower(CollisionCase):
    def test_travel_below_the_model_is_blocked(self):
        code, output = self.run_check(leave_tower(LOW))
        self.assertEqual(code, 1)
        self.assertIn("travel move", output)

    def test_travel_tolerance_limit(self):
        limit = TOP - check.TRAVEL_TOLERANCE
        self.assertEqual(self.problems(leave_tower(limit)), [])
        self.assertEqual(self.problems(leave_tower(math.nextafter(limit, math.inf))), [])
        self.assertEqual(self.problems(leave_tower(math.nextafter(limit, 0))), ["travel move"])

    def test_destination_at_the_tower_margin(self):
        x0, y0, x1, y1 = TOWER
        x, y = AT_TOWER
        margin = check.TOWER_MARGIN
        # the point at the margin, and the direction that leads further out
        sides = {"left": ((x0 - margin, y), (-1, 0)), "right": ((x1 + margin, y), (1, 0)),
                 "front": ((x, y0 - margin), (0, -1)), "back": ((x, y1 + margin), (0, 1))}
        for side, (edge, (dx, dy)) in sides.items():
            with self.subTest(side):
                inside = (edge[0] - dx * 0.001, edge[1] - dy * 0.001)
                outside = (edge[0] + dx * 0.001, edge[1] + dy * 0.001)
                self.assertEqual(self.problems(leave_tower(LOW, end=inside)), [])
                self.assertEqual(self.problems(leave_tower(LOW, end=edge)), [])
                self.assertEqual(self.problems(leave_tower(LOW, end=outside)), ["travel move"])

    def test_start_at_the_tower_margin(self):
        edge = TOWER[2] + check.TOWER_MARGIN
        y = AT_TOWER[1]
        for x, expected in ((edge - 0.001, ["travel move"]), (edge, ["travel move"]),
                            (edge + 0.001, [])):
            with self.subTest(x=x):
                self.assertEqual(self.problems(leave_tower(LOW, start=(x, y))), expected)

    def test_low_travel_between_model_points_passes(self):
        self.assertEqual(self.problems(leave_tower(LOW, start=AWAY, end=(150.0, 150.0))), [])

    def test_low_move_without_a_tower_passes(self):
        text = text_of("M83", model_layer(TOP), travel(*AT_TOWER), height(LOW), travel(*AWAY))
        self.assertEqual(self.problems(text), [])

    def test_absolute_extrusion(self):
        def left_at(z, last_move):
            return text_of("M82", "T0", "G92 E0", ";TYPE:Prime tower", height(0.2),
                           travel(10, 10), "G1 X30 Y30 E5", "G92 E0", ";TYPE:Outer wall",
                           height(TOP), travel(*AWAY), "G1 X110 Y100 E2", height(SAFE),
                           travel(30, 30), height(z), last_move)
        self.assertEqual(self.problems(left_at(LOW, "G1 X100 Y100 E2")), ["travel move"])
        self.assertEqual(self.problems(left_at(LOW, "G1 X100 Y100 E3")), [])


class PrintOrder(CollisionCase):
    def test_by_object_allows_low_travel(self):
        text = text_of("; print_sequence = by object", leave_tower(LOW))
        self.assertEqual(self.problems(text), [])

    def test_by_object_still_blocks_a_low_tool_change(self):
        text = text_of("; print_sequence = by object", change_at(LOW))
        self.assertEqual(self.problems(text), ["tool change"])

    def test_by_layer_blocks_low_travel(self):
        for comment in ("; print_sequence = by layer", "; print_sequence by layer"):
            with self.subTest(comment):
                self.assertEqual(self.problems(text_of(comment, leave_tower(LOW))), ["travel move"])


class Report(CollisionCase):
    def test_no_sparse_layers_setting_changes_the_advice(self):
        on = self.run_check(text_of(change_at(LOW), "; wipe_tower_no_sparse_layers = 1"))[1]
        off = self.run_check(text_of(change_at(LOW), "; wipe_tower_no_sparse_layers = 0"))[1]
        self.assertIn("No sparse layers", on)
        self.assertNotIn("No sparse layers", off)

    def test_says_where_and_how_bad(self):
        text = text_of(printed_model(), "M73 P42 R10", height(TOP), "T1", height(TOP - 4), "T0")
        output = self.run_check(text)[1]
        self.assertIn("Problem moves: 2 (of 2 tool changes)", output)
        self.assertIn("at about 42%", output)
        self.assertIn("Worst: nozzle -4.00 mm", output)


class Unverifiable(CollisionCase):
    def assert_not_verified(self, path):
        code, output = self.run_main(check, "--no-popup", path)
        self.assertEqual(code, 2)
        self.assertIn("NOT verified", output)

    def test_empty_file(self):
        self.assert_not_verified(self.write(""))

    def test_missing_file(self):
        self.assert_not_verified(str(self.folder / "missing.gcode"))

    def test_only_start_up_moves(self):
        self.assert_not_verified(self.write(text_of("M83", model_layer(1.0, "Custom"))))

    def test_moves_without_type_comments(self):
        self.assert_not_verified(self.write(text_of("M83", height(1.0), "G1 X1 Y1 E1")))


class AsOrcaRunsIt(CheckCase):
    """Orca acts on the exit code of the process."""

    def test_exit_codes(self):
        cases = {0: change_at(SAFE), 1: change_at(LOW), 2: ""}
        for expected, text in cases.items():
            with self.subTest(expected):
                code, _ = self.run_script("check_toolchange_collision.py", "--no-popup",
                                          self.write(text))
                self.assertEqual(code, expected)

    def test_missing_file_with_a_chinese_name(self):
        code, output = self.run_script("check_toolchange_collision.py", "--no-popup",
                                       str(self.folder / "200身.gcode"))
        self.assertEqual(code, 2)
        self.assertIn("NOT verified", output)


if __name__ == "__main__":
    unittest.main()
