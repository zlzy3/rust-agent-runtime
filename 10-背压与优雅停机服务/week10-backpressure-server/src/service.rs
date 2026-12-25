use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

#[derive(Clone, Copy, Debug)]
pub struct ServiceConfig {
    pub workers: usize,
    pub queue_capacity: usize,
    pub drain_timeout: Duration,
    pub force_timeout: Duration,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("worker、队列容量和两个停机期限都必须大于 0")]
    MustBePositive,
}

impl ServiceConfig {
    pub fn validate(self) -> Result<Self, ConfigError> {
        if self.workers == 0
            || self.queue_capacity == 0
            || self.drain_timeout.is_zero()
            || self.force_timeout.is_zero()
        {
            return Err(ConfigError::MustBePositive);
        }

        Ok(self)
    }
}

#[derive(Debug)]
pub struct Job {
    pub id: u64,
    pub work: Duration,
    pub should_fail: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum SubmitMode {
    Reject,
    Backpressure,
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum SubmitError {
    #[error("任务队列已满")]
    QueueFull,

    #[error("服务正在停机")]
    ShuttingDown,
}

#[derive(Default)]
pub struct Metrics {
    accepted: AtomicU64,
    rejected: AtomicU64,
    completed: AtomicU64,
    failed: AtomicU64,
    cancelled: AtomicU64,
    queued: AtomicU64,
    in_flight: AtomicU64,
    waiting_submitters: AtomicU64,
    max_queue: AtomicU64,
    submit_wait_micros: AtomicU64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct MetricsSnapshot {
    pub accepted: u64,
    pub rejected: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub queued: u64,
    pub in_flight: u64,
    pub waiting_submitters: u64,
    pub max_queue: u64,
    pub submit_wait_micros: u64,
}

impl Metrics {
    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            accepted: self.accepted.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            completed: self.completed.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            cancelled: self.cancelled.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
            in_flight: self.in_flight.load(Ordering::Relaxed),
            waiting_submitters: self.waiting_submitters.load(Ordering::Relaxed),
            max_queue: self.max_queue.load(Ordering::Relaxed),
            submit_wait_micros: self.submit_wait_micros.load(Ordering::Relaxed),
        }
    }
}

struct InFlightGuard {
    metrics: Arc<Metrics>,
}

impl InFlightGuard {
    fn new(metrics: Arc<Metrics>) -> Self {
        metrics.in_flight.fetch_add(1, Ordering::Relaxed);
        Self { metrics }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.metrics.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

struct WaitingGuard {
    metrics: Arc<Metrics>,
    started: std::time::Instant,
}

impl WaitingGuard {
    fn new(metrics: Arc<Metrics>) -> Self {
        metrics.waiting_submitters.fetch_add(1, Ordering::Relaxed);
        Self {
            metrics,
            started: std::time::Instant::now(),
        }
    }
}

impl Drop for WaitingGuard {
    fn drop(&mut self) {
        self.metrics
            .waiting_submitters
            .fetch_sub(1, Ordering::Relaxed);
        let elapsed = self.started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
        self.metrics
            .submit_wait_micros
            .fetch_add(elapsed, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct ServiceHandle {
    sender: mpsc::Sender<Job>,
    metrics: Arc<Metrics>,
    stop_accepting: CancellationToken,
    next_id: Arc<AtomicU64>,
}

pub struct ServiceRunner {
    receiver: Arc<Mutex<mpsc::Receiver<Job>>>,
    metrics: Arc<Metrics>,
    stop_accepting: CancellationToken,
    force_stop: CancellationToken,
    tracker: TaskTracker,
    config: ServiceConfig,
}

#[derive(Clone, Copy)]
enum WorkOutcome {
    Success,
    Failed,
    Cancelled,
}

async fn execute(job: &Job) -> WorkOutcome {
    tokio::time::sleep(job.work).await;

    if job.should_fail {
        WorkOutcome::Failed
    } else {
        WorkOutcome::Success
    }
}

async fn worker_loop(
    receiver: Arc<Mutex<mpsc::Receiver<Job>>>,
    metrics: Arc<Metrics>,
    stop_accepting: CancellationToken,
    force_stop: CancellationToken,
) {
    loop {
        let job = tokio::select! {
            biased;
            _ = force_stop.cancelled() => break,
            _ = stop_accepting.cancelled() => {
                let mut receiver = receiver.lock().await;
                match receiver.try_recv() {
                    Ok(job) => Some(job),
                    Err(_) => break,
                }
            }
            job = async {
                let mut receiver = receiver.lock().await;
                receiver.recv().await
            } => job,
        };

        let Some(job) = job else {
            break;
        };

        metrics.queued.fetch_sub(1, Ordering::Relaxed);
        let _in_flight = InFlightGuard::new(metrics.clone());

        let outcome = tokio::select! {
            biased;
            _ = force_stop.cancelled() => WorkOutcome::Cancelled,
            outcome = execute(&job) => outcome,
        };

        match outcome {
            WorkOutcome::Success => {
                metrics.completed.fetch_add(1, Ordering::Relaxed);
            }
            WorkOutcome::Failed => {
                metrics.failed.fetch_add(1, Ordering::Relaxed);
            }
            WorkOutcome::Cancelled => {
                metrics.cancelled.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

pub fn start(config: ServiceConfig) -> Result<(ServiceHandle, ServiceRunner), ConfigError> {
    let config = config.validate()?;
    let (sender, receiver) = mpsc::channel(config.queue_capacity);
    let receiver = Arc::new(Mutex::new(receiver));
    let metrics = Arc::new(Metrics::default());
    let stop_accepting = CancellationToken::new();
    let force_stop = CancellationToken::new();
    let tracker = TaskTracker::new();

    for _ in 0..config.workers {
        drop(tracker.spawn(worker_loop(
            receiver.clone(),
            metrics.clone(),
            stop_accepting.clone(),
            force_stop.clone(),
        )));
    }

    let handle = ServiceHandle {
        sender,
        metrics: metrics.clone(),
        stop_accepting: stop_accepting.clone(),
        next_id: Arc::new(AtomicU64::new(1)),
    };

    let runner = ServiceRunner {
        receiver,
        metrics,
        stop_accepting,
        force_stop,
        tracker,
        config,
    };

    Ok((handle, runner))
}

impl ServiceHandle {
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    fn record_accepted(&self) {
        self.metrics.accepted.fetch_add(1, Ordering::Relaxed);
        let queued = self.metrics.queued.fetch_add(1, Ordering::Relaxed) + 1;
        self.metrics.max_queue.fetch_max(queued, Ordering::Relaxed);
    }

    fn next_job(&self, work: Duration, should_fail: bool) -> Job {
        Job {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            work,
            should_fail,
        }
    }

    pub async fn submit(
        &self,
        work: Duration,
        should_fail: bool,
        mode: SubmitMode,
    ) -> Result<u64, SubmitError> {
        if self.stop_accepting.is_cancelled() {
            self.metrics.rejected.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitError::ShuttingDown);
        }

        let job = self.next_job(work, should_fail);
        let id = job.id;

        match mode {
            SubmitMode::Reject => {
                self.submit_reject(job)?;
            }
            SubmitMode::Backpressure => {
                self.submit_backpressure(job).await?;
            }
        }

        Ok(id)
    }

    fn submit_reject(&self, job: Job) -> Result<(), SubmitError> {
        match self.sender.try_reserve() {
            Ok(permit) => {
                // permit 已占住位置，但 Job 尚未对 worker 可见。
                self.record_accepted();
                permit.send(job);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Full(())) => {
                self.metrics.rejected.fetch_add(1, Ordering::Relaxed);
                Err(SubmitError::QueueFull)
            }
            Err(mpsc::error::TrySendError::Closed(())) => {
                self.metrics.rejected.fetch_add(1, Ordering::Relaxed);
                Err(SubmitError::ShuttingDown)
            }
        }
    }

    async fn submit_backpressure(&self, job: Job) -> Result<(), SubmitError> {
        // 守卫在进入等待前增加 waiting_submitters，退出时自动恢复。
        let _waiting = WaitingGuard::new(self.metrics.clone());

        let result = tokio::select! {
            biased;
            _ = self.stop_accepting.cancelled() => {
                Err(SubmitError::ShuttingDown)
            }
            result = self.sender.reserve() => {
                match result {
                    Ok(permit) => {
                        // 与快速模式相同：先记录，再让 Job 对 worker 可见。
                        self.record_accepted();
                        permit.send(job);
                        Ok(())
                    }
                    Err(_) => Err(SubmitError::ShuttingDown),
                }
            }
        };

        if result.is_err() {
            self.metrics.rejected.fetch_add(1, Ordering::Relaxed);
        }

        result
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ShutdownReport {
    pub forced: bool,
    pub force_expired: bool,
    pub queued_dropped: u64,
    pub metrics: MetricsSnapshot,
}

impl ServiceRunner {
    async fn drop_queued_jobs(&self) -> u64 {
        let mut receiver = self.receiver.lock().await;
        let mut dropped = 0;

        while receiver.try_recv().is_ok() {
            dropped += 1;
        }

        if dropped > 0 {
            self.metrics.queued.fetch_sub(dropped, Ordering::Relaxed);
            self.metrics.cancelled.fetch_add(dropped, Ordering::Relaxed);
        }

        dropped
    }

    pub async fn shutdown(self) -> ShutdownReport {
        // 第一步：拒绝新提交，并唤醒所有背压等待者。
        self.stop_accepting.cancel();

        // 第二步：关闭接收端。已排队任务仍可被取走，但新发送会失败。
        self.receiver.lock().await.close();
        self.tracker.close();

        let drain_expired = tokio::time::timeout(self.config.drain_timeout, self.tracker.wait())
            .await
            .is_err();

        let mut force_expired = false;

        if drain_expired {
            self.force_stop.cancel();

            force_expired = tokio::time::timeout(self.config.force_timeout, self.tracker.wait())
                .await
                .is_err();
        }

        let queued_dropped = self.drop_queued_jobs().await;

        ShutdownReport {
            forced: drain_expired,
            force_expired,
            queued_dropped,
            metrics: self.metrics.snapshot(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::task::JoinSet;

    fn test_config() -> ServiceConfig {
        ServiceConfig {
            workers: 1,
            queue_capacity: 2,
            drain_timeout: Duration::from_millis(100),
            force_timeout: Duration::from_millis(20),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reject_mode_stops_at_queue_capacity_before_workers_run() {
        let (service, runner) = start(test_config()).unwrap();

        // 当前线程测试在首次真正让出前，worker 尚未取走任务。
        for _ in 0..2 {
            service
                .submit(Duration::from_millis(10), false, SubmitMode::Reject)
                .await
                .unwrap();
        }

        for _ in 0..3 {
            assert_eq!(
                service
                    .submit(Duration::from_millis(10), false, SubmitMode::Reject)
                    .await,
                Err(SubmitError::QueueFull)
            );
        }

        assert_eq!(service.metrics().accepted, 2);
        assert_eq!(service.metrics().rejected, 3);

        let report = runner.shutdown().await;
        assert_eq!(report.metrics.completed, 2);
        assert_eq!(report.metrics.queued, 0);
        assert_eq!(report.metrics.in_flight, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn backpressure_accepts_all_jobs() {
        let (service, runner) = start(test_config()).unwrap();
        let mut submitters = JoinSet::new();

        for _ in 0..5 {
            let service = service.clone();
            submitters.spawn(async move {
                service
                    .submit(Duration::from_millis(10), false, SubmitMode::Backpressure)
                    .await
            });
        }

        while let Some(result) = submitters.join_next().await {
            result.unwrap().unwrap();
        }

        let report = runner.shutdown().await;
        assert_eq!(report.metrics.accepted, 5);
        assert_eq!(report.metrics.rejected, 0);
        assert_eq!(report.metrics.completed, 5);
        assert_eq!(report.metrics.waiting_submitters, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_wakes_waiting_submitter() {
        let (service, runner) = start(test_config()).unwrap();

        // 暂时独占接收端，防止 worker 在测试中提前腾出队列位置。
        let receiver = runner.receiver.clone();
        let receiver_guard = receiver.lock().await;

        for _ in 0..2 {
            service
                .submit(Duration::from_secs(1), false, SubmitMode::Reject)
                .await
                .unwrap();
        }

        let waiting_service = service.clone();
        let waiter = tokio::spawn(async move {
            waiting_service
                .submit(Duration::from_secs(1), false, SubmitMode::Backpressure)
                .await
        });

        tokio::task::yield_now().await;
        assert_eq!(service.metrics().waiting_submitters, 1);

        // shutdown 先取消 stop_accepting，因此无需等待接收锁就能唤醒提交者。
        let shutdown = tokio::spawn(runner.shutdown());
        let waiting_result = waiter.await.unwrap();
        assert_eq!(waiting_result, Err(SubmitError::ShuttingDown));

        drop(receiver_guard);
        let report = shutdown.await.unwrap();
        assert_eq!(report.metrics.rejected, 1);
        assert_eq!(report.metrics.waiting_submitters, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn forced_shutdown_cancels_running_and_queued_jobs() {
        let (service, runner) = start(test_config()).unwrap();

        // 队列容量 2，worker 取走 1 个后，仍有 2 个排队。
        for index in 0..3 {
            service
                .submit(Duration::from_secs(1), false, SubmitMode::Reject)
                .await
                .unwrap();

            if index == 0 {
                // 让 worker 取走第一个任务并开始执行，腾出一个队列位置。
                tokio::task::yield_now().await;
            }
        }

        let report = runner.shutdown().await;

        assert!(report.forced);
        assert!(!report.force_expired);
        assert_eq!(report.queued_dropped, 2);
        assert_eq!(report.metrics.cancelled, 3);
        assert_eq!(report.metrics.completed, 0);
        assert_eq!(report.metrics.queued, 0);
        assert_eq!(report.metrics.in_flight, 0);
        assert_eq!(report.metrics.accepted, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_succeeds_while_workers_are_idle() {
        let (service, runner) = start(test_config()).unwrap();

        service
            .submit(Duration::from_millis(10), false, SubmitMode::Reject)
            .await
            .unwrap();
        // 让 worker 完成唯一任务并回到空闲接收状态，同时保持 ServiceHandle 存活。
        tokio::time::sleep(Duration::from_millis(20)).await;

        let report = tokio::time::timeout(Duration::from_secs(1), runner.shutdown())
            .await
            .expect("空闲 worker 不应阻塞停机");

        assert_eq!(report.metrics.completed, 1);
        assert_eq!(report.metrics.queued, 0);
        assert_eq!(report.metrics.in_flight, 0);
        drop(service);
    }
}
