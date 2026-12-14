import unittest

from min_version import render


class ReleasePolicyTest(unittest.TestCase):
    def test_sync_replaces_only_the_marker_and_preserves_notes(self):
        notes = "First line\n<!-- oxitune-min-version: 1.2.0 -->\nLast line\n"
        expected = "First line\n<!-- oxitune-min-version: 1.10.0 -->\nLast line\n"
        self.assertEqual(render(notes, "v1.10.0", "v1.10.0"), expected)
        self.assertEqual(render(expected, "1.10.0", "v1.10.0"), expected)
        self.assertEqual(render(expected, "1.2.0", "v1.10.0"), notes)

    def test_initial_release_keeps_installation_instructions(self):
        self.assertEqual(
            render("Install\n", "0.1.0", "v1.0.0"),
            "<!-- oxitune-min-version: 0.1.0 -->\n\nInstall\n",
        )

    def test_rejects_unreachable_or_ambiguous_minimum(self):
        for floor in ("1.10.0", "1.2", "beta", "+1.0.0", "01.0.0", "0.0.18446744073709551616"):
            with self.subTest(floor=floor), self.assertRaises(ValueError):
                render("", floor, "v1.9.0")
        with self.assertRaises(ValueError):
            render("<!-- oxitune-min-version: 1.0.0 -->\n" * 2, "1.0.0", "v1.9.0")


if __name__ == "__main__":
    unittest.main()
