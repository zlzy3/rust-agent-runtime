mod runtime;

use runtime::{CrashPoint, ExecuteRequest, Runtime};

fn parse_crash(value: Option<&String>) -> Option<CrashPoint> {
    match value.map(String::as_str) {
        None | Some("none") => None,
        Some("before-claim") => Some(CrashPoint::BeforeClaimCommit),
        Some("after-claim") => Some(CrashPoint::AfterClaimCommit),
        Some("before-result") => Some(CrashPoint::BeforeResultCommit),
        Some("after-result") => Some(CrashPoint::AfterResultCommit),
        Some(other) => panic!("未知故障点：{other}"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("list");
    let mut runtime = Runtime::open("week11-recovery.db")?;

    match command {
        "execute" => {
            let key = args
                .get(2)
                .expect("用法：execute <key> <input> [crash-point]");
            let input = args.get(3).expect("缺少 input");
            let request = ExecuteRequest::new(key, input)?;

            if let Some(point) = parse_crash(args.get(4)) {
                runtime.set_crash_point(point);
            }

            match runtime.execute(request) {
                Ok(response) => println!("{response:#?}"),
                Err(error) => println!("执行中断：{error}"),
            }
        }
        "recover" => {
            let report = runtime.recover()?;
            println!("重置 Running：{}", report.reset);
            println!("恢复执行：{} 个任务", report.executed.len());

            for response in report.executed {
                println!("{response:#?}");
            }
        }
        "list" => {
            for job in runtime.list_jobs()? {
                println!(
                    "id={} key={} state={:?} attempts={} result={:?}",
                    job.id,
                    job.key.as_str(),
                    job.state,
                    job.attempts,
                    job.result,
                );
            }
        }
        _ => {
            eprintln!("用法：cargo run -- execute <key> <input> [crash-point]");
            eprintln!("      cargo run -- recover");
            eprintln!("      cargo run -- list");
        }
    }

    Ok(())
}
