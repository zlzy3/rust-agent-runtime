use crate::model::Task;
use crate::runtime::{RuntimeError, TaskResult};
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub jitter: bool,
}

#[derive(Debug, Error)]
pub enum RetryPolicyError {
    #[error("基础延迟必须大于 0")]
    InvalidBaseDelay,

    #[error("最大延迟必须在基础延迟与 60000ms 之间")]
    InvalidMaxDelay,

    #[error("本周 max_retries 不能超过 10")]
    TooManyRetries,
}

impl RetryPolicy {
    pub fn validate(self) -> Result<Self, RetryPolicyError> {
        if self.base_delay_ms == 0 {
            return Err(RetryPolicyError::InvalidBaseDelay);
        }

        if self.max_delay_ms < self.base_delay_ms || self.max_delay_ms > 60_000 {
            return Err(RetryPolicyError::InvalidMaxDelay);
        }

        if self.max_retries > 10 {
            return Err(RetryPolicyError::TooManyRetries);
        }

        Ok(self)
    }

    fn exponential_delay_ms(&self, failed_attempt: u32) -> u64 {
        let shift = failed_attempt.saturating_sub(1).min(20);
        let factor = 1u64 << shift;

        self.base_delay_ms
            .saturating_mul(factor)
            .min(self.max_delay_ms)
    }

    pub fn delay_for(&self, failed_attempt: u32, sequence: u64) -> Option<Duration> {
        if failed_attempt == 0 || failed_attempt > self.max_retries {
            return None;
        }

        let delay_ms = self.exponential_delay_ms(failed_attempt);

        let actual_ms = if self.jitter {
            let floor = delay_ms / 2;
            let width = delay_ms - floor;
            floor + sequence % (width + 1)
        } else {
            delay_ms
        };

        Some(Duration::from_millis(actual_ms))
    }
}

pub(crate) struct ScheduledTask {
    run_at: Instant,
    priority: u8,
    sequence: u64,
    attempt: u32,
    task: Task,
}

impl PartialEq for ScheduledTask {
    fn eq(&self, other: &Self) -> bool {
        self.run_at == other.run_at
            && self.priority == other.priority
            && self.sequence == other.sequence
            && self.attempt == other.attempt
            && self.task.id == other.task.id
    }
}

impl Eq for ScheduledTask {}

impl PartialOrd for ScheduledTask {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledTask {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .run_at
            .cmp(&self.run_at)
            .then_with(|| self.priority.cmp(&other.priority))
            .then_with(|| other.sequence.cmp(&self.sequence))
            .then_with(|| self.attempt.cmp(&other.attempt))
            .then_with(|| self.task.id.cmp(&other.task.id))
    }
}

pub struct RetryScheduler {
    policy: RetryPolicy,
    heap: BinaryHeap<ScheduledTask>,
    next_sequence: u64,
}

impl RetryScheduler {
    pub fn new(policy: RetryPolicy) -> Result<Self, RetryPolicyError> {
        Ok(Self {
            policy: policy.validate()?,
            heap: BinaryHeap::new(),
            next_sequence: 0,
        })
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.heap.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.heap.peek().map(|item| item.run_at)
    }

    fn push(&mut self, task: Task, attempt: u32, priority: u8, run_at: Instant) {
        let sequence = self.next_sequence;
        self.next_sequence += 1;

        self.heap.push(ScheduledTask {
            run_at,
            priority,
            sequence,
            attempt,
            task,
        });
    }

    pub fn schedule_initial(&mut self, task: Task, priority: u8, now: Instant) {
        self.push(task, 1, priority, now);
    }

    pub fn schedule_retry(
        &mut self,
        task: Task,
        failed_attempt: u32,
        priority: u8,
        now: Instant,
    ) -> Option<Duration> {
        let sequence = self.next_sequence;
        let delay = self.policy.delay_for(failed_attempt, sequence)?;

        self.push(task, failed_attempt + 1, priority, now + delay);
        Some(delay)
    }

    pub(crate) fn pop_ready(&mut self, now: Instant) -> Option<ScheduledTask> {
        let is_ready = self.heap.peek().is_some_and(|item| item.run_at <= now);

        if is_ready { self.heap.pop() } else { None }
    }
}

pub struct RetryRunReport {
    pub results: Vec<TaskResult>,
    pub attempts: usize,
    pub retries: usize,
    pub exhausted: usize,
    pub failure_reasons: BTreeMap<String, u64>,
    pub elapsed: Duration,
}

#[derive(Debug, Error)]
pub enum RetryRuntimeError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),

    #[error(transparent)]
    Policy(#[from] RetryPolicyError),

    #[error("任务 ID 重复：{0}")]
    DuplicateTask(String),
}

pub struct PlannedTask {
    pub task: Task,
    pub priority: u8,
}

pub fn run_with_retries(
    planned_tasks: Vec<PlannedTask>,
    worker_count: usize,
    queue_capacity: usize,
    policy: RetryPolicy,
) -> Result<RetryRunReport, RetryRuntimeError> {
    let started = Instant::now();
    let mut scheduler = RetryScheduler::new(policy)?;
    let mut seen = HashSet::new();
    let now = Instant::now();

    for planned in planned_tasks {
        if !seen.insert(planned.task.id.clone()) {
            return Err(RetryRuntimeError::DuplicateTask(planned.task.id));
        }

        scheduler.schedule_initial(planned.task, planned.priority, now);
    }

    let mut final_results = Vec::new();
    let mut attempts = 0;
    let mut retries = 0;
    let mut exhausted = 0;
    let mut failure_reasons = BTreeMap::new();

    loop {
        let now = Instant::now();
        let mut batch = Vec::new();

        while let Some(scheduled) = scheduler.pop_ready(now) {
            batch.push(scheduled);
        }

        if batch.is_empty() {
            match scheduler.next_due() {
                Some(due) => {
                    let wait = due.saturating_duration_since(Instant::now());
                    std::thread::sleep(wait);
                    continue;
                }
                None => break,
            }
        }

        let mut originals = HashMap::new();
        let mut tasks = Vec::with_capacity(batch.len());

        for scheduled in batch {
            originals.insert(
                scheduled.task.id.clone(),
                (
                    scheduled.attempt,
                    scheduled.priority,
                    scheduled.task.clone(),
                ),
            );
            tasks.push(scheduled.task);
        }

        attempts += tasks.len();
        let report = crate::runtime::run(tasks, worker_count, queue_capacity)?;

        for result in report.results {
            let (attempt, priority, original) = originals
                .remove(&result.task_id)
                .expect("每个执行结果都必须能找回本次原任务");

            if result.state == crate::runtime::TerminalState::Succeeded {
                final_results.push(result);
                continue;
            }

            *failure_reasons.entry(result.message.clone()).or_default() += 1;

            match scheduler.schedule_retry(original, attempt, priority, Instant::now()) {
                Some(_delay) => {
                    retries += 1;
                }
                None => {
                    exhausted += 1;
                    final_results.push(result);
                }
            }
        }
    }

    final_results.sort_by(|left, right| left.task_id.cmp(&right.task_id));

    Ok(RetryRunReport {
        results: final_results,
        attempts,
        retries,
        exhausted,
        failure_reasons,
        elapsed: started.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskKind, TaskState};

    fn task(id: &str, kind: TaskKind) -> Task {
        Task {
            id: id.to_string(),
            kind,
            dependencies: Vec::new(),
            input: "input".to_string(),
            history: vec![TaskState::Pending],
        }
    }

    #[test]
    fn backoff_is_capped_and_bounded() {
        let policy = RetryPolicy {
            max_retries: 3,
            base_delay_ms: 20,
            max_delay_ms: 50,
            jitter: false,
        };

        assert_eq!(policy.delay_for(1, 0), Some(Duration::from_millis(20)));
        assert_eq!(policy.delay_for(2, 0), Some(Duration::from_millis(40)));
        assert_eq!(policy.delay_for(3, 0), Some(Duration::from_millis(50)));
        assert_eq!(policy.delay_for(4, 0), None);
        assert_eq!(policy.delay_for(0, 0), None);
    }

    #[test]
    fn deterministic_jitter_stays_in_range() {
        let policy = RetryPolicy {
            max_retries: 2,
            base_delay_ms: 40,
            max_delay_ms: 40,
            jitter: true,
        };

        let first = policy.delay_for(1, 7).unwrap();
        let repeated = policy.delay_for(1, 7).unwrap();

        assert_eq!(first, repeated);
        assert!(first >= Duration::from_millis(20));
        assert!(first <= Duration::from_millis(40));
    }

    #[test]
    fn heap_orders_by_time_priority_and_sequence() {
        let policy = RetryPolicy {
            max_retries: 1,
            base_delay_ms: 1,
            max_delay_ms: 1,
            jitter: false,
        };

        let mut scheduler = RetryScheduler::new(policy).unwrap();
        let now = Instant::now();

        scheduler.schedule_initial(task("low", TaskKind::Echo), 1, now);
        scheduler.schedule_initial(task("high", TaskKind::Echo), 9, now);
        scheduler.schedule_initial(
            task("later", TaskKind::Echo),
            10,
            now + Duration::from_millis(10),
        );

        assert_eq!(scheduler.pop_ready(now).unwrap().task.id, "high");
        assert_eq!(scheduler.pop_ready(now).unwrap().task.id, "low");
        assert!(scheduler.pop_ready(now).is_none());

        assert_eq!(
            scheduler
                .pop_ready(now + Duration::from_millis(10))
                .unwrap()
                .task
                .id,
            "later"
        );
    }

    #[test]
    fn runtime_retries_until_exhausted() {
        let planned_tasks = vec![
            PlannedTask {
                task: task("echo", TaskKind::Echo),
                priority: 1,
            },
            PlannedTask {
                task: task("fail", TaskKind::Fail),
                priority: 1,
            },
        ];

        let policy = RetryPolicy {
            max_retries: 2,
            base_delay_ms: 1,
            max_delay_ms: 2,
            jitter: false,
        };

        let report = run_with_retries(planned_tasks, 2, 1, policy).unwrap();

        assert_eq!(report.results.len(), 2);
        assert_eq!(report.attempts, 4);
        assert_eq!(report.retries, 2);
        assert_eq!(report.exhausted, 1);
        assert_eq!(report.failure_reasons.get("任务按定义执行失败"), Some(&3));
    }

    #[test]
    fn zero_retries_means_one_attempt() {
        let planned_tasks = vec![PlannedTask {
            task: task("fail", TaskKind::Fail),
            priority: 1,
        }];

        let policy = RetryPolicy {
            max_retries: 0,
            base_delay_ms: 1,
            max_delay_ms: 1,
            jitter: false,
        };

        let report = run_with_retries(planned_tasks, 1, 1, policy).unwrap();

        assert_eq!(report.attempts, 1);
        assert_eq!(report.retries, 0);
        assert_eq!(report.exhausted, 1);
        assert_eq!(report.results.len(), 1);
    }
}
