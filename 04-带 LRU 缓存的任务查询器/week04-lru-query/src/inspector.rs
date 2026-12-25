use crate::model::{Task, TaskState};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InspectError {
    #[error("无法打开 {path}: {source}")]
    Open {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("读取第 {line} 行时失败: {source}")]
    Read {
        line: usize,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug)]
pub struct LineError {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub total_lines: usize,
    pub blank_lines: usize,
    pub valid_tasks: usize,
    pub state_counts: HashMap<TaskState, usize>,
    // 保存所有通过检查的任务，供后续建图使用。
    pub tasks: Vec<Task>,
    pub errors: Vec<LineError>,
}

impl Report {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

fn inspect_line(line: &str, seen_ids: &mut HashSet<String>) -> Result<Task, String> {
    let task: Task =
        serde_json::from_str(line).map_err(|error| format!("JSON 或字段校验失败：{error}"))?;

    task.validate()?;

    // insert 返回 false，表示 ID 已存在。
    if !seen_ids.insert(task.id.clone()) {
        return Err(format!("重复任务 ID：{}", task.id));
    }

    // 将任务所有权交给调用方。
    Ok(task)
}

pub fn inspect_file(path: &Path) -> Result<Report, InspectError> {
    let file = File::open(path).map_err(|source| InspectError::Open {
        path: path.display().to_string(),
        source,
    })?;

    let reader = BufReader::new(file);
    let mut seen_ids = HashSet::new();
    let mut report = Report::default();

    for (index, line_result) in reader.lines().enumerate() {
        let line_number = index + 1;
        report.total_lines += 1;

        // 读取失败属于全局错误，直接结束文件检查。
        let line = line_result.map_err(|source| InspectError::Read {
            line: line_number,
            source,
        })?;

        if line.trim().is_empty() {
            report.blank_lines += 1;
            continue;
        }

        match inspect_line(&line, &mut seen_ids) {
            Ok(task) => {
                report.valid_tasks += 1;

                if let Some(state) = task.final_state() {
                    *report.state_counts.entry(state).or_insert(0) += 1;
                }

                // 统计完成后，再把任务移动进报告。
                report.tasks.push(task);
            }
            Err(message) => {
                // 保存坏行信息，继续处理后续行。
                report.errors.push(LineError {
                    line: line_number,
                    message,
                });
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_line_rejects_duplicate_id() {
        let line = r#"{"id":"task-001","kind":"echo","input":"hello","history":["pending"]}"#;
        let mut seen_ids = HashSet::new();

        let task = inspect_line(line, &mut seen_ids).unwrap();
        assert_eq!(task.id, "task-001");
        assert!(seen_ids.contains("task-001"));

        let error = inspect_line(line, &mut seen_ids).unwrap_err();
        assert!(error.contains("重复任务 ID"), "{error}");
    }

    #[test]
    fn inspect_line_reports_invalid_lines_without_polluting_seen_ids() {
        let mut seen_ids = HashSet::new();

        let bad_json = r#"{"id":"task-001","kind":"echo""#;
        assert!(
            inspect_line(bad_json, &mut seen_ids)
                .unwrap_err()
                .contains("JSON")
        );

        let bad_wait = r#"{"id":"task-002","kind":"wait","input":"abc","history":["pending"]}"#;
        assert!(
            inspect_line(bad_wait, &mut seen_ids)
                .unwrap_err()
                .contains("非负整数")
        );

        let bad_history =
            r#"{"id":"task-003","kind":"echo","input":"x","history":["pending","succeeded"]}"#;
        assert!(
            inspect_line(bad_history, &mut seen_ids)
                .unwrap_err()
                .contains("非法状态转换")
        );

        let unknown_field =
            r#"{"id":"task-004","kind":"echo","input":"x","history":["pending"],"extra":true}"#;
        assert!(
            inspect_line(unknown_field, &mut seen_ids)
                .unwrap_err()
                .contains("JSON")
        );

        assert!(seen_ids.is_empty());
    }

    #[test]
    fn inspect_file_accepts_valid_example() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/tasks.jsonl");
        let report = inspect_file(&path).unwrap();

        assert_eq!(report.total_lines, 3);
        assert_eq!(report.blank_lines, 0);
        assert_eq!(report.valid_tasks, 3);
        assert!(report.errors.is_empty());
        assert!(report.is_valid());
        assert_eq!(report.state_counts.get(&TaskState::Pending), Some(&1));
        assert_eq!(
            report
                .state_counts
                .get(&TaskState::Running)
                .copied()
                .unwrap_or(0),
            0
        );
        assert_eq!(report.state_counts.get(&TaskState::Succeeded), Some(&1));
        assert_eq!(report.state_counts.get(&TaskState::Failed), Some(&1));
    }

    #[test]
    fn inspect_file_collects_every_bad_line_in_invalid_example() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/invalid-tasks.jsonl");
        let report = inspect_file(&path).unwrap();

        assert_eq!(report.total_lines, 6);
        assert_eq!(report.valid_tasks, 1);
        assert_eq!(report.errors.len(), 5);
        assert!(!report.is_valid());

        let lines: Vec<usize> = report.errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, vec![2, 3, 4, 5, 6]);

        assert!(report.errors[0].message.contains("重复任务 ID"));
        assert!(report.errors[1].message.contains("非负整数毫秒"));
        assert!(report.errors[2].message.contains("非法状态转换"));
        assert!(report.errors[3].message.contains("JSON"));
        assert!(report.errors[4].message.contains("JSON"));
        assert_eq!(report.state_counts.get(&TaskState::Pending), Some(&1));
    }

    #[test]
    fn inspect_file_returns_open_error_for_missing_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/not-exists.jsonl");
        let error = inspect_file(&path).unwrap_err();

        assert!(matches!(error, InspectError::Open { .. }));
        assert!(error.to_string().contains("无法打开"));
    }

    #[test]
    fn inspect_file_skips_blank_lines_and_keeps_line_numbers() {
        let path = std::env::temp_dir().join(format!(
            "week01-task-inspector-blank-{}.jsonl",
            std::process::id()
        ));
        let content = "\n{\"id\":\"task-001\",\"kind\":\"echo\",\"input\":\"ok\",\"history\":[\"pending\"]}\n   \n{\"id\":\"task-002\",\"kind\":\"echo\",\"input\":\"bad\",\"history\":[\"running\"]}\n";
        std::fs::write(&path, content).unwrap();

        let report = inspect_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(report.total_lines, 4);
        assert_eq!(report.blank_lines, 2);
        assert_eq!(report.valid_tasks, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].line, 4);
    }
}
