use crate::model::Task;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalState {
    Succeeded,
    Failed,
}

#[derive(Debug, Error)]
pub enum ExecutionError {
    #[error("Wait 参数必须是毫秒整数，实际为 {0}")]
    InvalidWaitInput(String),

    #[error("任务按定义执行失败")]
    SimulatedFailure,
}

#[derive(Debug)]
pub struct TaskResult {
    pub task_id: String,
    pub state: TerminalState,
    pub message: String,
    pub elapsed: Duration,
}

fn run_kind(task: &Task) -> Result<String, ExecutionError> {
    match task.kind {
        crate::model::TaskKind::Echo => Ok(task.input.clone()),
        crate::model::TaskKind::Wait => {
            let millis = task
                .input
                .parse::<u64>()
                .map_err(|_| ExecutionError::InvalidWaitInput(task.input.clone()))?;

            thread::sleep(Duration::from_millis(millis));
            Ok(format!("waited {millis} ms"))
        }
        crate::model::TaskKind::Fail => Err(ExecutionError::SimulatedFailure),
    }
}

fn execute(task: Task) -> TaskResult {
    let started = Instant::now();
    let outcome = run_kind(&task);

    let (state, message) = match outcome {
        Ok(output) => (TerminalState::Succeeded, output),
        Err(error) => (TerminalState::Failed, error.to_string()),
    };

    TaskResult {
        task_id: task.id,
        state,
        message,
        elapsed: started.elapsed(),
    }
}

pub struct RunReport {
    pub results: Vec<TaskResult>,
    pub elapsed: Duration,
}

impl RunReport {
    pub fn succeeded(&self) -> usize {
        self.results
            .iter()
            .filter(|result| matches!(result.state, TerminalState::Succeeded))
            .count()
    }

    pub fn failed(&self) -> usize {
        self.results
            .iter()
            .filter(|result| matches!(result.state, TerminalState::Failed))
            .count()
    }
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("工作线程数量必须大于 0")]
    InvalidWorkerCount,

    #[error("任务队列容量必须大于 0")]
    InvalidQueueCapacity,

    #[error("本周只执行独立任务，任务 {0} 仍包含依赖")]
    DependenciesNotSupported(String),

    #[error("任务通道已经关闭，无法继续提交")]
    JobChannelClosed,

    #[error("{0} 个工作线程发生 panic")]
    WorkerPanic(usize),

    #[error("结果数量不完整：提交 {expected}，收到 {actual}")]
    Incomplete { expected: usize, actual: usize },
}

pub fn run(
    tasks: Vec<Task>,
    worker_count: usize,
    queue_capacity: usize,
) -> Result<RunReport, RuntimeError> {
    let started = Instant::now();

    if worker_count == 0 {
        return Err(RuntimeError::InvalidWorkerCount);
    }

    if queue_capacity == 0 {
        return Err(RuntimeError::InvalidQueueCapacity);
    }

    if let Some(task) = tasks.iter().find(|task| !task.dependencies.is_empty()) {
        return Err(RuntimeError::DependenciesNotSupported(task.id.clone()));
    }

    let expected = tasks.len();
    let (job_tx, job_rx) = mpsc::sync_channel::<Task>(queue_capacity);
    let (result_tx, result_rx) = mpsc::channel::<TaskResult>();

    let shared_jobs = Arc::new(Mutex::new(job_rx));
    let mut handles = Vec::with_capacity(worker_count);

    for worker_id in 0..worker_count {
        let jobs_for_worker = Arc::clone(&shared_jobs);
        let results_for_worker = result_tx.clone();

        let handle = thread::spawn(move || {
            worker_loop(worker_id, jobs_for_worker, results_for_worker);
        });

        handles.push(handle);
    }

    // 主线程不再发送结果，关闭自己持有的结果发送端。
    drop(result_tx);

    // 主线程也不再持有接收端；所有 worker 退出后，Receiver 会真正关闭。
    drop(shared_jobs);

    let mut submit_failed = false;

    for task in tasks {
        if job_tx.send(task).is_err() {
            submit_failed = true;
            break;
        }
    }

    // 无论中途是否失败，都不再允许新任务进入。
    drop(job_tx);

    let mut panicked = 0;

    for handle in handles {
        if handle.join().is_err() {
            panicked += 1;
        }
    }

    if submit_failed {
        return Err(RuntimeError::JobChannelClosed);
    }

    if panicked > 0 {
        return Err(RuntimeError::WorkerPanic(panicked));
    }

    let mut results: Vec<TaskResult> = result_rx.into_iter().collect();

    if results.len() != expected {
        return Err(RuntimeError::Incomplete {
            expected,
            actual: results.len(),
        });
    }

    results.sort_by(|left, right| left.task_id.cmp(&right.task_id));

    Ok(RunReport {
        results,
        elapsed: started.elapsed(),
    })
}

fn worker_loop(worker_id: usize, jobs: Arc<Mutex<Receiver<Task>>>, results: Sender<TaskResult>) {
    loop {
        let received = {
            let receiver = jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            receiver.recv()
        };

        let task = match received {
            Ok(task) => task,
            Err(_) => break,
        };

        let result = execute(task);

        if results.send(result).is_err() {
            break;
        }
    }

    eprintln!("worker {worker_id} stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskKind, TaskState};
    use std::collections::HashSet;

    fn task(id: &str, kind: TaskKind, input: &str) -> Task {
        Task {
            id: id.to_string(),
            kind,
            dependencies: Vec::new(),
            input: input.to_string(),
            history: vec![TaskState::Pending],
        }
    }

    #[test]
    fn bounded_queue_processes_every_task_once() {
        let tasks = vec![
            task("echo-a", TaskKind::Echo, "hello"),
            task("wait-a", TaskKind::Wait, "5"),
            task("fail-a", TaskKind::Fail, "expected"),
            task("echo-b", TaskKind::Echo, "rust"),
        ];

        let report = run(tasks, 2, 1).unwrap();

        assert_eq!(report.results.len(), 4);
        assert_eq!(report.succeeded(), 3);
        assert_eq!(report.failed(), 1);

        let ids: HashSet<&str> = report
            .results
            .iter()
            .map(|result| result.task_id.as_str())
            .collect();

        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn invalid_wait_input_is_a_task_failure() {
        let tasks = vec![
            task("before", TaskKind::Echo, "ok"),
            task("bad-wait", TaskKind::Wait, "not-a-number"),
            task("after", TaskKind::Echo, "still runs"),
        ];

        let report = run(tasks, 2, 1).unwrap();

        assert_eq!(report.succeeded(), 2);
        assert_eq!(report.failed(), 1);

        let bad = report
            .results
            .iter()
            .find(|result| result.task_id == "bad-wait")
            .unwrap();

        assert_eq!(bad.state, TerminalState::Failed);
    }

    #[test]
    fn invalid_configuration_is_rejected() {
        assert!(matches!(
            run(Vec::new(), 0, 1),
            Err(RuntimeError::InvalidWorkerCount)
        ));

        assert!(matches!(
            run(Vec::new(), 1, 0),
            Err(RuntimeError::InvalidQueueCapacity)
        ));
    }

    #[test]
    fn dependent_tasks_are_rejected() {
        let mut dependent = task("render", TaskKind::Echo, "render");
        dependent.dependencies.push("fetch".to_string());

        assert!(matches!(
            run(vec![dependent], 2, 1),
            Err(RuntimeError::DependenciesNotSupported(id)) if id == "render"
        ));
    }
}
