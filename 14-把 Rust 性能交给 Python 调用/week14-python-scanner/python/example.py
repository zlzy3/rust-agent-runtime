from week14_python_scanner import Scanner, scan_once

patterns = ["aba", "ba", "bab", "aba"]
scanner = Scanner(patterns)

print("pattern_count =", scanner.pattern_count)
print("single =", scanner.scan("ababa", "aho"))
print("batch =", scanner.scan_batch(["ababa", "Rust"], "naive"))
print("once =", scan_once("ababa", patterns, "aho"))

try:
    Scanner([""])
except ValueError as error:
    print("空模式被转换为 ValueError：", error)
