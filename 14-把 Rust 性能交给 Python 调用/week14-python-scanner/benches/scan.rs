use criterion::{BenchmarkId, Criterion, Throughput};
use std::hint::black_box;
use week14_python_scanner::{Algorithm, MultiScanner};

fn bench_scan(criterion: &mut Criterion) {
    let scanner = MultiScanner::new(vec![
        "error".to_owned(),
        "timeout".to_owned(),
        "warning".to_owned(),
        "or".to_owned(),
    ])
    .unwrap();

    let mut group = criterion.benchmark_group("multi-pattern-scan");

    for lines in [100, 1_000] {
        let text = "error timeout warning error\n".repeat(lines);
        group.throughput(Throughput::Bytes(text.len() as u64));

        for algorithm in [Algorithm::Naive, Algorithm::AhoCorasick] {
            group.bench_with_input(
                BenchmarkId::new(algorithm.name(), lines),
                &text,
                |bencher, text| {
                    bencher.iter(|| {
                        let result = scanner.scan(black_box(text.as_str()), algorithm);
                        black_box(result)
                    });
                },
            );
        }
    }

    group.finish();
}

criterion::criterion_group!(benches, bench_scan);
criterion::criterion_main!(benches);
