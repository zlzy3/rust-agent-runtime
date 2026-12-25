// 本周入口只构造任务，不调用历史校验方法；保留模型供测试和后续章节使用。
#[allow(dead_code)]
mod model;
mod runtime;

use crate::model::{Task, TaskKind, TaskState};

fn task(id: &str, kind: TaskKind, input: &str) -> Task {
    Task {
        id: id.to_string(),
        kind,
        dependencies: Vec::new(),
        input: input.to_string(),
        history: vec![TaskState::Pending],
    }
}

fn sample_tasks() -> Vec<Task> {
    vec![
        task("echo-a", TaskKind::Echo, "hello"),
        task("wait-a", TaskKind::Wait, "30"),
        task("fail-a", TaskKind::Fail, "expected failure"),
        task("echo-b", TaskKind::Echo, "rust"),
        task("wait-b", TaskKind::Wait, "20"),
        task("echo-c", TaskKind::Echo, "threads"),
    ]
}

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

    let report = runtime::run(sample_tasks(), workers, capacity)?;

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
        "成功={}，失败={}，总计={}，总耗时={} ms",
        report.succeeded(),
        report.failed(),
        report.results.len(),
        report.elapsed.as_millis(),
    );

    Ok(())
}
