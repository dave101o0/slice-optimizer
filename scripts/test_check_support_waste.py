"""Tests for check_support_waste.py."""
import math
import sys
import unittest
from unittest import mock

import check_support_waste as check
from gcode_fixtures import CheckCase, text_of

MAX_PURGE = 8.0          # the --max-purge default; the script has no constant for it
DIAMETER = 1.75          # what the script assumes when the file does not say
DENSITY = 1.24
LIMIT_DENSITY = 1.25     # with this one, some length weighs exactly each limit
YES, NO = 6, 7           # what a Windows message box returns


def grams(mm, diameter=DIAMETER, density=DENSITY):
    return mm * math.pi * (diameter / 2) ** 2 / 1000 * density


def length_for(weight, density=LIMIT_DENSITY):
    """The filament length that weighs exactly `weight` grams."""
    mm = weight / grams(1.0, density=density)
    while grams(mm, density=density) < weight:
        mm = math.nextafter(mm, math.inf)
    while grams(mm, density=density) > weight:
        mm = math.nextafter(mm, 0)
    assert grams(mm, density=density) == weight, f"no length weighs exactly {weight} g"
    return mm


def next_length(mm, direction):
    """The nearest length that weighs more or less than `mm` does."""
    other = mm
    while grams(other, density=LIMIT_DENSITY) == grams(mm, density=LIMIT_DENSITY):
        other = math.nextafter(other, direction)
    return other


def extrude(mm):
    return f"G1 X10 Y10 E{mm!r}"


def feature(kind, mm=100.0):
    return [f";TYPE:{kind}", extrude(mm)]


def tower(mm, section="CP TOOLCHANGE WIPE", kind="Prime tower"):
    return [f";TYPE:{kind}", f"; {section}", extrude(mm), "; WIPE_TOWER_END"]


def config(support="0,1,0,0", density="1.24,1.24,1.24,1.24", diameter="1.75,1.75,1.75,1.75"):
    """The settings the slicer writes at the end of the file. None leaves one out."""
    values = {"filament_density": density, "filament_diameter": diameter,
              "filament_is_support": support}
    return [f"; {key} = {value}" for key, value in values.items() if value is not None]


LIMIT_SETTINGS = {"density": ",".join([repr(LIMIT_DENSITY)] * 4)}


def with_support(*parts, **settings):
    """A part on toolhead 1, then whatever toolhead 2 (the support filament) prints."""
    return text_of("M83", "T0", feature("Outer wall"), "T1", *parts, config(**settings))


class WasteCase(CheckCase):
    def run_check(self, text, *args):
        return self.run_main(check, "--no-popup", *args, self.write(text))

    def assert_passes(self, text, *args):
        code, output = self.run_check(text, *args)
        self.assertEqual(code, 0, output)
        return output

    def assert_blocked(self, text, *args):
        code, output = self.run_check(text, *args)
        self.assertEqual(code, 1, output)
        self.assertIn("WRONG PLACE", output)
        return output

    def assert_not_verified(self, path, *args):
        code, output = self.run_main(check, "--no-popup", *args, path)
        self.assertEqual(code, 2, output)
        self.assertIn("NOT verified", output)


class Features(WasteCase):
    def test_interface_only_passes(self):
        output = self.assert_passes(with_support(feature("Support interface")))
        self.assertIn(f"Toolhead 2: {grams(100):.2f} g support interface, 0.00 g purge, 1 swaps",
                      output)

    def test_support_filament_anywhere_else_is_blocked(self):
        for kind in ("Outer wall", "Inner wall", "Sparse infill", "Top surface", "Support",
                     "Support transition", "Brim", "Skirt", "Ironing"):
            with self.subTest(kind):
                output = self.assert_blocked(with_support(feature(kind)))
                self.assertIn(f"used for {kind.lower()}", output)

    def test_main_filament_may_print_anything(self):
        self.assert_passes(text_of("M83", "T0", feature("Outer wall"), feature("Support"),
                                   tower(100, "WIPE_TOWER_START"), config()))

    def test_start_up_priming_is_ignored(self):
        self.assert_passes(with_support(feature("Custom")))
        self.assert_passes(with_support(extrude(100)).replace(";TYPE:Outer wall\n", ""))

    def test_waste_tolerance_limit(self):
        def printing(mm):
            return with_support(feature("Sparse infill", mm), **LIMIT_SETTINGS)
        limit = length_for(check.WASTE_TOLERANCE)
        self.assert_passes(printing(next_length(limit, 0)))
        self.assert_passes(printing(limit))
        self.assert_blocked(printing(next_length(limit, math.inf)))


class Ironing(WasteCase):
    def test_after_support_interface_passes(self):
        self.assert_passes(with_support(feature("Support interface"), feature("Ironing")))

    def test_second_ironing_of_the_supports_passes(self):
        self.assert_passes(with_support(feature("Support interface"), feature("Ironing"),
                                        feature("Ironing")))

    def test_ironing_of_the_part_is_blocked(self):
        output = self.assert_blocked(with_support(feature("Top surface", 0.001),
                                                  feature("Ironing")))
        self.assertIn("used for ironing", output)

    def test_part_ironing_after_supports_were_ironed_is_blocked(self):
        self.assert_blocked(with_support(feature("Support interface"), feature("Ironing"),
                                         feature("Top surface", 0.001), feature("Ironing")))


class Tower(WasteCase):
    def test_walls_are_blocked(self):
        for section, kind in (("WIPE_TOWER_START", "Prime tower"),
                              ("CP TOOLCHANGE START", "Prime tower"),
                              ("CP EMPTY GRID START", "Prime tower"),
                              ("WIPE_TOWER_START", "Wipe tower")):
            with self.subTest(section=section, kind=kind):
                output = self.assert_blocked(with_support(tower(100, section, kind)))
                self.assertIn("used for tower wall", output)

    def test_unload_and_wipe_are_purge(self):
        for section in ("CP TOOLCHANGE UNLOAD", "CP TOOLCHANGE WIPE"):
            with self.subTest(section):
                output = self.assert_passes(with_support(tower(100, section)))
                self.assertIn(f"{grams(100):.2f} g purge", output)

    def test_wall_after_a_purge_is_blocked(self):
        self.assert_blocked(with_support(tower(100), ";TYPE:Prime tower", extrude(100)))


class Purge(WasteCase):
    def assert_asks(self, mm, asks, *args):
        output = self.assert_passes(with_support(tower(mm), **LIMIT_SETTINGS), *args)
        self.assertEqual("HIGH SUPPORT FILAMENT PURGE" in output, asks, output)

    def test_default_limit(self):
        limit = length_for(MAX_PURGE)
        self.assert_asks(next_length(limit, 0), False)
        self.assert_asks(limit, False)
        self.assert_asks(next_length(limit, math.inf), True)

    def test_given_limit(self):
        limit = repr(grams(100.0, density=LIMIT_DENSITY))
        self.assert_asks(next_length(100.0, 0), False, "--max-purge", limit)
        self.assert_asks(100.0, False, "--max-purge", limit)
        self.assert_asks(next_length(100.0, math.inf), True, "--max-purge", limit)

    def test_purges_add_up(self):
        half = length_for(MAX_PURGE) / 2 + 1
        output = self.assert_passes(with_support(tower(half), tower(half), **LIMIT_SETTINGS))
        self.assertIn("HIGH SUPPORT FILAMENT PURGE", output)

    def test_report_names_the_prime_volume(self):
        heavy = with_support(tower(length_for(MAX_PURGE) * 2))
        self.assertIn("now unknown mm3", self.assert_passes(heavy))
        self.assertIn("now 40 mm3", self.assert_passes(text_of(heavy, "; prime_volume = 40")))

    def test_blocked_report_includes_heavy_purge(self):
        output = self.assert_blocked(with_support(tower(length_for(MAX_PURGE) * 2),
                                                  feature("Sparse infill")))
        self.assertIn("g purged (limit 8 g)", output)


@unittest.skipUnless(sys.platform == "win32", "the script only asks on Windows")
class Popup(WasteCase):
    def answer(self, text, reply=YES):
        with mock.patch.object(check, "popup_box", return_value=reply) as box:
            code, _ = self.run_main(check, self.write(text))
        return code, box

    def test_heavy_purge_exports_only_on_yes(self):
        heavy = with_support(tower(length_for(MAX_PURGE) * 2))
        self.assertEqual(self.answer(heavy, YES)[0], 0)
        self.assertEqual(self.answer(heavy, NO)[0], 1)

    def test_blocked_stays_blocked_whatever_is_clicked(self):
        code, box = self.answer(with_support(feature("Sparse infill")), YES)
        self.assertEqual((code, box.call_count), (1, 1))

    def test_unverifiable_file_shows_a_box(self):
        code, box = self.answer("")
        self.assertEqual((code, box.call_count), (2, 1))

    def test_clean_file_shows_none(self):
        code, box = self.answer(with_support(feature("Support interface")))
        self.assertEqual((code, box.call_count), (0, 0))


class SupportTool(WasteCase):
    def setUp(self):
        super().setUp()
        # Toolhead 3 prints infill, although the file says toolhead 2 is the support.
        self.text = text_of("M83", "T1", feature("Support interface"),
                            "T2", feature("Sparse infill"), config())

    def test_detected_from_the_file(self):
        self.assertNotIn("Toolhead 3", self.assert_passes(self.text))

    def test_given_wins_over_detected(self):
        self.assertIn("Toolhead 3", self.assert_blocked(self.text, "--support-tool", "3"))

    def test_given_works_when_the_file_does_not_say(self):
        text = text_of("M83", "T1", feature("Sparse infill"), config(support=None))
        self.assert_blocked(text, "--support-tool", "2")
        self.assert_passes(text, "--support-tool", "1")

    def test_neither_given_nor_in_the_file(self):
        self.assert_not_verified(self.write(with_support(support=None)))


class Settings(WasteCase):
    def test_supports_off(self):
        output = self.assert_passes(with_support(feature("Sparse infill"), support="0,0,0,0"))
        self.assertIn("no support filament used", output)

    def test_support_filament_loaded_but_unused(self):
        output = self.assert_passes(text_of("M83", "T0", feature("Outer wall"), config()))
        self.assertIn("no support filament used", output)

    def test_one_filament(self):
        output = self.assert_passes(text_of("M83", feature("Support"),
                                            config("0", "1.24", "1.75")))
        self.assertIn("no support filament used", output)

    def test_semicolon_list(self):
        self.assert_blocked(with_support(feature("Sparse infill"), support="0;1;0;0"))

    def test_two_support_filaments(self):
        text = text_of("M83", "T1", feature("Sparse infill"), "T2", feature("Outer wall"),
                       config("0,1,1,0"))
        output = self.assert_blocked(text)
        self.assertIn("Toolhead 2:", output)
        self.assertIn("Toolhead 3:", output)

    def test_density_and_diameter_of_the_support_filament_are_used(self):
        text = with_support(feature("Support interface"), density="1,2,1,1",
                            diameter="1.75,2.85,1.75,1.75")
        self.assertIn(f"{grams(100, 2.85, 2):.2f} g support interface", self.assert_passes(text))

    def test_missing_or_short_density_and_diameter(self):
        for density, diameter in ((None, None), ("", ""), ("9", "9")):
            with self.subTest(density=density):
                text = with_support(feature("Support interface"), density=density,
                                    diameter=diameter)
                self.assertIn(f"{grams(100):.2f} g support interface", self.assert_passes(text))

    def test_header_comments_with_a_colon_are_not_settings(self):
        text = text_of("; filament_density: 9,9", with_support(feature("Support interface"),
                                                               density=None))
        self.assertIn(f"{grams(100):.2f} g support interface", self.assert_passes(text))

    def test_unreadable_values(self):
        for name in ("support", "density", "diameter"):
            with self.subTest(name):
                text = with_support(feature("Support interface"), **{name: "0,nil"})
                self.assert_not_verified(self.write(text))


class Extrusion(WasteCase):
    def weight_of(self, *moves):
        output = self.assert_passes(with_support(";TYPE:Support interface", *moves))
        return float(output.split("Toolhead 2: ")[1].split(" g")[0])

    def test_absolute_extrusion_with_resets(self):
        moves = ("M82", "G92 E0", extrude(400), extrude(1000), "G92 E0", extrude(1000))
        self.assertEqual(self.weight_of(*moves), round(grams(2000), 2))

    def test_only_printing_moves_count(self):
        moves = (extrude(1000), "G1 E-500", "G1 E500", "G1 X1 Y1 E-500", "G1 X1 Y1")
        self.assertEqual(self.weight_of(*moves), round(grams(1000), 2))

    def test_arcs_count(self):
        self.assert_blocked(with_support(";TYPE:Sparse infill", "G2 X1 Y1 I1 J1 E100",
                                         "G3 X1 Y1 I1 J1 E100"))


class Unverifiable(WasteCase):
    def test_empty_file(self):
        self.assert_not_verified(self.write(""))

    def test_empty_file_with_a_given_tool(self):
        self.assert_not_verified(self.write(""), "--support-tool", "2")

    def test_missing_file(self):
        self.assert_not_verified(str(self.folder / "missing.gcode"))

    def test_settings_without_printing_moves(self):
        self.assert_not_verified(self.write(text_of(config())))


class AsOrcaRunsIt(CheckCase):
    """Orca acts on the exit code of the process."""

    def test_exit_codes(self):
        cases = {0: with_support(feature("Support interface")),
                 1: with_support(feature("Sparse infill")),
                 2: ""}
        for expected, text in cases.items():
            with self.subTest(expected):
                code, _ = self.run_script("check_support_waste.py", "--no-popup", self.write(text))
                self.assertEqual(code, expected)


if __name__ == "__main__":
    unittest.main()
