use week14_python_scanner::{Algorithm, MultiScanner, PatternMatch};

fn parse_algorithm(value: &str) -> Option<Algorithm> {
    match value {
        "naive" => Some(Algorithm::Naive),
        "aho" => Some(Algorithm::AhoCorasick),
        _ => None,
    }
}

fn print_matches(scanner: &MultiScanner, text: &str, matches: &[PatternMatch]) {
    for item in matches {
        let matched = &text[item.start..item.end];
        let pattern = &scanner.patterns()[item.pattern_index];
        println!(
            "pattern={} {:?} matched={:?} range={}..{}",
            item.pattern_index, pattern, matched, item.start, item.end,
        );
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("demo");

    match command {
        "demo" => run_demo()?,
        "scan" => {
            let algorithm = args
                .get(2)
                .and_then(|value| parse_algorithm(value))
                .expect("算法应为 naive 或 aho");
            let text = args.get(3).expect("缺少待扫描文本");
            let patterns = args[4..].to_vec();
            let scanner = MultiScanner::new(patterns)?;
            let matches = scanner.scan(text, algorithm);
            print_matches(&scanner, text, &matches);
        }
        _ => {
            eprintln!("用法：cargo run -- demo");
            eprintln!("      cargo run -- scan <naive|aho> <text> <patterns...>");
        }
    }

    Ok(())
}

fn run_demo() -> Result<(), Box<dyn std::error::Error>> {
    let text = "ababa";
    let patterns = ["aba", "ba", "bab", "aba"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let scanner = MultiScanner::new(patterns)?;

    println!("规则：{:?}", scanner.patterns());
    let naive = scanner.scan(text, Algorithm::Naive);
    let aho = scanner.scan(text, Algorithm::AhoCorasick);
    assert_eq!(naive, aho);

    println!("=== naive ===");
    print_matches(&scanner, text, &naive);
    println!("=== aho ===");
    print_matches(&scanner, text, &aho);

    let log = "Rust\r\n诈骗 Rust\r\n";
    let log_scanner = MultiScanner::new(vec!["Rust".to_owned(), "诈骗".to_owned()])?;

    for item in log_scanner.scan_log(log, Algorithm::AhoCorasick) {
        println!(
            "line={} pattern={} range={}..{}",
            item.line, item.pattern_index, item.start, item.end,
        );
    }

    let repeated = "ababa".repeat(100);
    let naive = scanner.scan(&repeated, Algorithm::Naive);
    println!("重复文本匹配数量：{}", naive.len());

    Ok(())
}
