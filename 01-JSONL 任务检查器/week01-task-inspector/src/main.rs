mod inspector;
mod model;

use crate::inspector::Report;
use crate::model::TaskState;
use std::path::PathBuf;
use std::process::ExitCode;

fn parse_path(mut args: impl Iterator<Item = String>) -> Result<PathBuf, String> {
    const USAGE: &str = "用法：week01-task-inspector <tasks.jsonl>";

    let path = args.next().ok_or_else(|| USAGE.to_string())?;

    // 第一个路径之后还有参数，也属于用法错误。
    if args.next().is_some() {
        return Err(USAGE.to_string());
    }

    Ok(PathBuf::from(path))
}

fn print_report(report: &Report) {
    println!("检查完成");
    println!("总行数：{}", report.total_lines);
    println!("空行数：{}", report.blank_lines);
    println!("有效任务：{}", report.valid_tasks);
    println!("错误行数：{}", report.errors.len());

    for state in [
        TaskState::Pending,
        TaskState::Running,
        TaskState::Succeeded,
        TaskState::Failed,
    ] {
        let count = report.state_counts.get(&state).copied().unwrap_or(0);
        println!("{state}：{count}");
    }

    for error in &report.errors {
        eprintln!("第 {} 行：{}", error.line, error.message);
    }
}

fn main() -> ExitCode {
    let path = match parse_path(std::env::args().skip(1)) {
        Ok(path) => path,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    match inspector::inspect_file(&path) {
        Ok(report) => {
            print_report(&report);

            if report.is_valid() {
                ExitCode::SUCCESS
            } else {
                // 文件检查完成，但至少有一行数据非法。
                ExitCode::from(2)
            }
        }
        Err(error) => {
            eprintln!("错误：{error}");
            ExitCode::from(1)
        }
    }
}
