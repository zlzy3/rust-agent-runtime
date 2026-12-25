import unittest
from week14_python_scanner import Scanner, scan_once


class ScannerTests(unittest.TestCase):
    def setUp(self):
        self.scanner = Scanner(["aba", "ba", "bab", "aba"])

    def test_overlap_and_duplicates(self):
        expected = [
            (0, 0, 3),
            (3, 0, 3),
            (1, 1, 3),
            (2, 1, 4),
            (0, 2, 5),
            (3, 2, 5),
            (1, 3, 5),
        ]
        self.assertEqual(self.scanner.pattern_count, 4)
        self.assertEqual(self.scanner.scan("ababa", "aho"), expected)
        self.assertEqual(self.scanner.scan("ababa", "naive"), expected)

    def test_batch_preserves_order(self):
        texts = ["ababa", "Rust", "ba"]
        batch = self.scanner.scan_batch(texts, "aho")
        singles = [self.scanner.scan(text, "aho") for text in texts]
        self.assertEqual(batch, singles)

    def test_empty_pattern_is_value_error(self):
        with self.assertRaises(ValueError):
            Scanner(["error", ""])

    def test_multiline_pattern_is_value_error(self):
        with self.assertRaises(ValueError):
            Scanner(["two\nlines"])

    def test_unknown_algorithm_is_value_error(self):
        with self.assertRaises(ValueError):
            self.scanner.scan("ababa", "unknown")

    def test_once_matches_reused_scanner(self):
        once = scan_once("ababa", ["aba", "ba", "bab", "aba"], "aho")
        reused = self.scanner.scan("ababa", "aho")
        self.assertEqual(once, reused)


if __name__ == "__main__":
    unittest.main()
