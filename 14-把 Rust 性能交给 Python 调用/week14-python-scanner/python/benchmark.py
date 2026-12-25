from statistics import median
from time import perf_counter_ns
from week14_python_scanner import Scanner

TEXTS = [
    f"line={index} error timeout warning error"
    for index in range(1_000)
]
PATTERNS = ["error", "timeout", "warning", "or"]
ROUNDS = 5


def match_count(batches):
    return sum(len(matches) for matches in batches)


def measure(function):
    samples = []
    result = None

    for _ in range(ROUNDS):
        started = perf_counter_ns()
        result = function()
        samples.append(perf_counter_ns() - started)

    return median(samples) / 1_000_000, result


def throughput(count, elapsed_ms):
    if elapsed_ms <= 0:
        return 0.0
    return count / (elapsed_ms / 1000)


def run(algorithm):
    build_started = perf_counter_ns()
    scanner = Scanner(PATTERNS)
    build_ms = (perf_counter_ns() - build_started) / 1_000_000

    # 预热：避免把首次路径初始化当作稳定表现。
    scanner.scan_batch(TEXTS[:10], algorithm)

    single_ms, singles = measure(
        lambda: [scanner.scan(text, algorithm) for text in TEXTS]
    )
    batch_ms, batches = measure(
        lambda: scanner.scan_batch(TEXTS, algorithm)
    )

    assert singles == batches
    count = match_count(batches)

    print(f"algorithm = {algorithm}")
    print(f"build_ms = {build_ms:.3f}")
    print(f"single_median_ms = {single_ms:.3f}")
    print(f"batch_median_ms = {batch_ms:.3f}")
    print(f"texts = {len(TEXTS)}")
    print(f"matches = {count}")
    print(f"single_texts_per_sec = {throughput(len(TEXTS), single_ms):.2f}")
    print(f"batch_texts_per_sec = {throughput(len(TEXTS), batch_ms):.2f}")


if __name__ == "__main__":
    run("naive")
    run("aho")
