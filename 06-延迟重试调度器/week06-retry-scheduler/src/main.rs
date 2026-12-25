// 本周入口只构造任务并处理重试报告，不调用模型校验和第五周报告统计方法。
#[allow(dead_code)]
mod model;
mod retry;
#[allow(dead_code)]
mod runtime;

use crate::model::{Task, TaskKind, TaskState};
use crate::retry::PlannedTask;

fn task(id: &str, kind: TaskKind, input: &str) -> Task {
    Task {
        id: id.to_string(),
        kind,
        dependencies: Vec::new(),
        input: input.to_string(),
        history: vec![TaskState::Pending],
    }
}

fn planned(id: &str, kind: TaskKind, input: &str, priority: u8) -> PlannedTask {
    PlannedTask {
        task: task(id, kind, input),
        priority,
    }
}

fn sample_tasks() -> Vec<PlannedTask> {
    vec![
        planned("echo-a", TaskKind::Echo, "hello", 1),
        planned("fail-a", TaskKind::Fail, "expected failure", 3),
        planned("echo-b", TaskKind::Echo, "rust", 2),
        planned("wait-a", TaskKind::Wait, "5", 1),
    ]
}

use crate::retry::RetryPolicy;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);

    let workers = args
        .next()
        .unwrap_or_else(|| "3".to_string())
        .parse::<usize>()?;

    let capacity = args
        .next()
        .unwrap_or_else(|| "2".to_string())
        .parse::<usize>()?;

    let policy = RetryPolicy {
        max_retries: 2,
        base_delay_ms: 20,
        max_delay_ms: 50,
        jitter: false,
    };

    let report = retry::run_with_retries(sample_tasks(), workers, capacity, policy)?;

    for result in &report.results {
        println!(
            "{} | {:?} | {} | {} ms",
            result.task_id,
            result.state,
            result.message,
            result.elapsed.as_millis(),
        );
    }

    println!(
        "最终任务={}，总尝试={}，实际重试={}，耗尽={}，总耗时={} ms",
        report.results.len(),
        report.attempts,
        report.retries,
        report.exhausted,
        report.elapsed.as_millis(),
    );

    for (reason, count) in &report.failure_reasons {
        println!("失败原因：{reason}，次数={count}");
    }

    Ok(())
}
