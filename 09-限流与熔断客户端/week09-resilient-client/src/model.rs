use serde::{Deserialize, Serialize};
use std::fmt;

// Deserialize：允许 serde 从 JSON 字符串构造枚举。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Echo,
    Wait,
    Fail,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

fn can_transition(from: TaskState, to: TaskState) -> bool {
    match from {
        TaskState::Pending => matches!(to, TaskState::Running | TaskState::Cancelled),
        TaskState::Running => matches!(
            to,
            TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled
        ),
        TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled => false,
    }
}

pub fn is_terminal(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Succeeded | TaskState::Failed | TaskState::Cancelled
    )
}

impl fmt::Display for TaskState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub kind: TaskKind,
    // 没有 dependencies 字段时，使用 Vec 的默认值，也就是空数组。
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub input: String,
    pub history: Vec<TaskState>,
}

impl Task {
    // &self：只借用任务，调用方在校验后仍然拥有任务。
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("任务 ID 不能为空".to_string());
        }

        // 使用无符号整数，同时排除负数和非数字。
        if self.kind == TaskKind::Wait && self.input.parse::<u64>().is_err() {
            return Err("wait 任务的 input 必须是非负整数毫秒".to_string());
        }

        // 传入任务的历史字段，并用 ? 传播校验错误。
        validate_history(&self.history)?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn final_state(&self) -> Option<TaskState> {
        // 将 Option<&TaskState> 转换为 Option<TaskState>。
        self.history.last().copied()
    }
}

pub fn validate_history(history: &[TaskState]) -> Result<(), String> {
    let Some((&first, remaining)) = history.split_first() else {
        return Err("history 不能为空".to_string());
    };

    if first != TaskState::Pending {
        return Err("history 必须从 pending 开始".to_string());
    }

    // current 始终是“已经校验通过的最后一个状态”。
    let mut current = first;

    for &next in remaining {
        if !can_transition(current, next) {
            return Err(format!("非法状态转换：{current} -> {next}"));
        }

        // 只有当前转换合法，才推进 current。
        current = next;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskState::{Cancelled, Failed, Pending, Running, Succeeded};

    fn make_task(id: &str, kind: TaskKind, input: &str, history: Vec<TaskState>) -> Task {
        Task {
            id: id.to_string(),
            kind,
            dependencies: Vec::new(),
            input: input.to_string(),
            history,
        }
    }

    #[test]
    fn task_kind_uses_snake_case_and_rejects_unknown_values() {
        assert_eq!(
            serde_json::from_str::<TaskKind>("\"echo\"").unwrap(),
            TaskKind::Echo
        );
        assert_eq!(
            serde_json::from_str::<TaskKind>("\"wait\"").unwrap(),
            TaskKind::Wait
        );
        assert_eq!(
            serde_json::from_str::<TaskKind>("\"fail\"").unwrap(),
            TaskKind::Fail
        );
        assert!(serde_json::from_str::<TaskKind>("\"unknown\"").is_err());
    }

    #[test]
    fn task_state_maps_to_json_and_display_strings() {
        let cases = [
            (Pending, "pending"),
            (Running, "running"),
            (Succeeded, "succeeded"),
            (Failed, "failed"),
            (Cancelled, "cancelled"),
        ];

        for (state, text) in cases {
            let json = format!("\"{text}\"");
            assert_eq!(serde_json::from_str::<TaskState>(&json).unwrap(), state);
            assert_eq!(state.as_str(), text);
            assert_eq!(state.to_string(), text);
        }

        assert!(serde_json::from_str::<TaskState>("\"unknown\"").is_err());
    }

    #[test]
    fn only_defined_transitions_are_legal() {
        let states = [Pending, Running, Succeeded, Failed, Cancelled];
        let legal = [
            (Pending, Running),
            (Pending, Cancelled),
            (Running, Succeeded),
            (Running, Failed),
            (Running, Cancelled),
        ];

        for &from in &states {
            for &to in &states {
                assert_eq!(
                    can_transition(from, to),
                    legal.contains(&(from, to)),
                    "{from} -> {to}"
                );
            }
        }
    }

    #[test]
    fn validate_history_accepts_valid_chains() {
        assert!(validate_history(&[Pending]).is_ok());
        assert!(validate_history(&[Pending, Cancelled]).is_ok());
        assert!(validate_history(&[Pending, Running, Succeeded]).is_ok());
        assert!(validate_history(&[Pending, Running, Failed]).is_ok());
        assert!(validate_history(&[Pending, Running, Cancelled]).is_ok());
    }

    #[test]
    fn validate_history_rejects_empty_or_bad_start() {
        assert!(validate_history(&[]).is_err());
        assert!(validate_history(&[Running]).is_err());
        assert!(validate_history(&[Succeeded]).is_err());
        assert!(validate_history(&[Failed]).is_err());
        assert!(validate_history(&[Cancelled]).is_err());
    }

    #[test]
    fn validate_history_rejects_illegal_transition() {
        let error = validate_history(&[Pending, Succeeded]).unwrap_err();
        assert!(error.contains("pending -> succeeded"), "{error}");
        assert!(validate_history(&[Pending, Running, Succeeded, Failed]).is_err());
        assert!(validate_history(&[Pending, Running, Cancelled, Failed]).is_err());
    }

    #[test]
    fn validate_accepts_normal_tasks() {
        let echo = make_task("task-1", TaskKind::Echo, "hello", vec![Pending]);
        let wait_zero = make_task("task-2", TaskKind::Wait, "0", vec![Pending]);
        let wait_running = make_task("task-3", TaskKind::Wait, "10", vec![Pending, Running]);
        let fail = make_task(
            "task-4",
            TaskKind::Fail,
            "boom",
            vec![Pending, Running, Failed],
        );

        assert!(echo.validate().is_ok());
        assert!(wait_zero.validate().is_ok());
        assert!(wait_running.validate().is_ok());
        assert!(fail.validate().is_ok());
    }

    #[test]
    fn validate_rejects_blank_id() {
        let task = make_task("   ", TaskKind::Echo, "hello", vec![Pending]);
        let error = task.validate().unwrap_err();
        assert!(error.contains("ID"), "{error}");
    }

    #[test]
    fn validate_wait_input_must_be_non_negative_integer() {
        for input in ["", "abc", "-1", "10ms", "18446744073709551616"] {
            let task = make_task("task-1", TaskKind::Wait, input, vec![Pending]);
            let error = task.validate().unwrap_err();
            assert!(error.contains("非负整数毫秒"), "{input}: {error}");
        }
    }

    #[test]
    fn task_json_rejects_unknown_field_kind_and_state() {
        let unknown_field =
            r#"{"id":"a","kind":"echo","input":"x","history":["pending"],"extra":1}"#;
        let unknown_kind = r#"{"id":"a","kind":"sleep","input":"x","history":["pending"]}"#;
        let unknown_state = r#"{"id":"a","kind":"echo","input":"x","history":["pending","done"]}"#;

        assert!(serde_json::from_str::<Task>(unknown_field).is_err());
        assert!(serde_json::from_str::<Task>(unknown_kind).is_err());
        assert!(serde_json::from_str::<Task>(unknown_state).is_err());
    }

    #[test]
    fn final_state_returns_last_state_or_none() {
        let task = make_task(
            "task-1",
            TaskKind::Echo,
            "x",
            vec![Pending, Running, Succeeded],
        );
        assert_eq!(task.final_state(), Some(Succeeded));

        let empty = make_task("task-2", TaskKind::Echo, "x", Vec::new());
        assert_eq!(empty.final_state(), None);
    }
}
