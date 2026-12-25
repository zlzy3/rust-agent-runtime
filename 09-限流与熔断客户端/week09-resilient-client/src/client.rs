use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("下游暂时不可用")]
    Unavailable,
}

#[async_trait]
pub trait ModelApi: Send + Sync {
    async fn generate(&self, prompt: &str) -> Result<String, ModelError>;
}

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("客户端限流，请等待 {retry_after_ms} ms")]
    RateLimited { retry_after_ms: u64 },

    #[error("熔断器打开，请等待 {retry_after_ms} ms")]
    CircuitOpen { retry_after_ms: u64 },

    #[error("半开探测正在进行")]
    HalfOpenBusy,

    #[error("调用超过 {timeout_ms} ms")]
    Timeout { timeout_ms: u128 },

    #[error("下游调用失败：{0}")]
    Downstream(ModelError),
}

const TOKEN_SCALE: u64 = 1_000;

struct TokenBucket {
    capacity_units: u64,
    tokens: u64,
    refill_per_second: u32,
    last_refill: Instant,
}

impl TokenBucket {
    fn new(capacity: u32, refill_per_second: u32, now: Instant) -> Self {
        Self {
            capacity_units: u64::from(capacity) * TOKEN_SCALE,
            tokens: u64::from(capacity) * TOKEN_SCALE,
            refill_per_second,
            last_refill: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed_ms = now
            .duration_since(self.last_refill)
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;

        if elapsed_ms == 0 {
            return;
        }

        let added = elapsed_ms.saturating_mul(u64::from(self.refill_per_second));
        self.tokens = self.tokens.saturating_add(added).min(self.capacity_units);
        self.last_refill = now;
    }

    fn try_acquire(&mut self, now: Instant) -> Result<(), Duration> {
        self.refill(now);

        if self.tokens >= TOKEN_SCALE {
            self.tokens -= TOKEN_SCALE;
            return Ok(());
        }

        let missing = TOKEN_SCALE - self.tokens;
        let rate = u64::from(self.refill_per_second);
        let wait_ms = missing.div_ceil(rate);

        Err(Duration::from_millis(wait_ms.max(1)))
    }
}

#[derive(Clone, Copy)]
enum CallOutcome {
    Success,
    Failure,
}

struct CallRecord {
    at: Instant,
    outcome: CallOutcome,
}

struct SlidingWindow {
    duration: Duration,
    records: VecDeque<CallRecord>,
    failures: u32,
}

impl SlidingWindow {
    fn new(duration: Duration) -> Self {
        Self {
            duration,
            records: VecDeque::new(),
            failures: 0,
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(front) = self.records.front() {
            if now.duration_since(front.at) < self.duration {
                break;
            }

            let expired = self.records.pop_front().expect("front 已确认存在");

            if matches!(expired.outcome, CallOutcome::Failure) {
                self.failures -= 1;
            }
        }
    }

    fn record(&mut self, now: Instant, outcome: CallOutcome) {
        self.prune(now);

        if matches!(outcome, CallOutcome::Failure) {
            self.failures += 1;
        }

        self.records.push_back(CallRecord { at: now, outcome });
    }
}

enum Circuit {
    Closed(SlidingWindow),
    Open { opened_at: Instant },
    HalfOpen { probe_in_flight: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CircuitStatus {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Clone, Copy, Debug)]
pub struct ResilienceConfig {
    pub bucket_capacity: u32,
    pub refill_per_second: u32,
    pub timeout: Duration,
    pub window: Duration,
    pub failure_threshold: u32,
    pub open_duration: Duration,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("令牌桶容量、补充速率、超时、窗口、失败阈值和开放时间都必须大于 0")]
    MustBePositive,
}

impl ResilienceConfig {
    pub fn validate(self) -> Result<Self, ConfigError> {
        if self.bucket_capacity == 0
            || self.refill_per_second == 0
            || self.timeout.is_zero()
            || self.window.is_zero()
            || self.failure_threshold == 0
            || self.open_duration.is_zero()
        {
            return Err(ConfigError::MustBePositive);
        }

        Ok(self)
    }
}

struct ResilienceState {
    circuit: Circuit,
    bucket: TokenBucket,
    generation: u64,
}

pub struct ResilientClient {
    api: Arc<dyn ModelApi>,
    config: ResilienceConfig,
    state: Mutex<ResilienceState>,
}

#[derive(Clone, Copy)]
struct CallPermit {
    half_open: bool,
    generation: u64,
}

impl ResilientClient {
    pub fn new(api: Arc<dyn ModelApi>, config: ResilienceConfig) -> Result<Self, ConfigError> {
        let config = config.validate()?;
        let now = Instant::now();

        Ok(Self {
            api,
            config,
            state: Mutex::new(ResilienceState {
                circuit: Circuit::Closed(SlidingWindow::new(config.window)),
                bucket: TokenBucket::new(config.bucket_capacity, config.refill_per_second, now),
                generation: 0,
            }),
        })
    }

    pub async fn status(&self) -> CircuitStatus {
        let state = self.state.lock().await;

        match &state.circuit {
            Circuit::Closed(_) => CircuitStatus::Closed,
            Circuit::Open { .. } => CircuitStatus::Open,
            Circuit::HalfOpen { .. } => CircuitStatus::HalfOpen,
        }
    }

    async fn before_call(&self) -> Result<CallPermit, ClientError> {
        let now = Instant::now();
        let mut state = self.state.lock().await;

        let half_open = match &mut state.circuit {
            Circuit::Closed(window) => {
                window.prune(now);
                false
            }
            Circuit::Open { opened_at } => {
                let elapsed = now.duration_since(*opened_at);

                if elapsed < self.config.open_duration {
                    let remaining = self.config.open_duration - elapsed;
                    return Err(ClientError::CircuitOpen {
                        retry_after_ms: remaining.as_millis().min(u128::from(u64::MAX)) as u64,
                    });
                }

                state.circuit = Circuit::HalfOpen {
                    probe_in_flight: true,
                };
                state.generation += 1;
                true
            }
            Circuit::HalfOpen { probe_in_flight } => {
                if *probe_in_flight {
                    return Err(ClientError::HalfOpenBusy);
                }

                *probe_in_flight = true;
                true
            }
        };

        if let Err(wait) = state.bucket.try_acquire(now) {
            if half_open {
                state.circuit = Circuit::HalfOpen {
                    probe_in_flight: false,
                };
            }

            return Err(ClientError::RateLimited {
                retry_after_ms: wait.as_millis().min(u128::from(u64::MAX)) as u64,
            });
        }

        Ok(CallPermit {
            half_open,
            generation: state.generation,
        })
    }

    async fn after_call(&self, permit: CallPermit, outcome: CallOutcome) {
        let now = Instant::now();
        let mut state = self.state.lock().await;

        if permit.generation != state.generation {
            return;
        }

        if permit.half_open {
            state.circuit = match outcome {
                CallOutcome::Success => Circuit::Closed(SlidingWindow::new(self.config.window)),
                CallOutcome::Failure => Circuit::Open { opened_at: now },
            };
            state.generation += 1;
            return;
        }

        let should_open = match &mut state.circuit {
            Circuit::Closed(window) => {
                window.record(now, outcome);
                window.failures >= self.config.failure_threshold
            }
            Circuit::Open { .. } | Circuit::HalfOpen { .. } => false,
        };

        if should_open {
            state.circuit = Circuit::Open { opened_at: now };
            state.generation += 1;
        }
    }

    pub async fn call(&self, prompt: &str) -> Result<String, ClientError> {
        let permit = self.before_call().await?;

        let timed = tokio::time::timeout(self.config.timeout, self.api.generate(prompt)).await;

        let (outcome, response) = match timed {
            Ok(Ok(text)) => (CallOutcome::Success, Ok(text)),
            Ok(Err(error)) => (CallOutcome::Failure, Err(ClientError::Downstream(error))),
            Err(_) => (
                CallOutcome::Failure,
                Err(ClientError::Timeout {
                    timeout_ms: self.config.timeout.as_millis(),
                }),
            ),
        };

        self.after_call(permit, outcome).await;
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockModelApi, MockResponse};

    fn test_config() -> ResilienceConfig {
        ResilienceConfig {
            bucket_capacity: 2,
            refill_per_second: 1,
            timeout: Duration::from_millis(10),
            window: Duration::from_millis(100),
            failure_threshold: 2,
            open_duration: Duration::from_millis(50),
        }
    }

    fn circuit_config() -> ResilienceConfig {
        ResilienceConfig {
            bucket_capacity: 10,
            refill_per_second: 100,
            ..test_config()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn token_bucket_rejects_and_refills() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Success]));
        let client = ResilientClient::new(api, test_config()).unwrap();

        assert!(client.call("one").await.is_ok());
        assert!(client.call("two").await.is_ok());
        assert!(matches!(
            client.call("three").await,
            Err(ClientError::RateLimited { .. })
        ));

        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(client.call("after-refill").await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn circuit_opens_and_recovers() {
        let api = Arc::new(MockModelApi::new(vec![
            MockResponse::Unavailable,
            MockResponse::Unavailable,
            MockResponse::Success,
        ]));

        let client = ResilientClient::new(api.clone(), circuit_config()).unwrap();

        assert!(client.call("first").await.is_err());
        assert!(client.call("second").await.is_err());
        assert_eq!(client.status().await, CircuitStatus::Open);

        assert!(matches!(
            client.call("rejected").await,
            Err(ClientError::CircuitOpen { .. })
        ));
        assert_eq!(api.calls(), 2);

        tokio::time::advance(Duration::from_millis(50)).await;

        assert!(client.call("probe").await.is_ok());
        assert_eq!(client.status().await, CircuitStatus::Closed);
        assert_eq!(api.calls(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_is_a_circuit_failure() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::DelaySuccess(
            Duration::from_millis(100),
        )]));

        let client = ResilientClient::new(api, test_config()).unwrap();

        assert!(matches!(
            client.call("slow").await,
            Err(ClientError::Timeout { timeout_ms: 10 })
        ));

        assert!(matches!(
            client.call("slow-again").await,
            Err(ClientError::Timeout { timeout_ms: 10 })
        ));

        // 两次超时都进入窗口，达到阈值 2 后打开熔断。
        assert_eq!(client.status().await, CircuitStatus::Open);
    }

    #[tokio::test(start_paused = true)]
    async fn failures_outside_window_do_not_open_circuit() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Unavailable]));

        let client = ResilientClient::new(api, circuit_config()).unwrap();

        assert!(client.call("first").await.is_err());
        tokio::time::advance(Duration::from_millis(101)).await;
        assert!(client.call("second").await.is_err());

        assert_eq!(client.status().await, CircuitStatus::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn half_open_allows_only_one_probe() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Unavailable]));

        let client = ResilientClient::new(api, circuit_config()).unwrap();

        assert!(client.call("first").await.is_err());
        assert!(client.call("second").await.is_err());
        tokio::time::advance(Duration::from_millis(50)).await;

        // 白盒取得第一个探测许可，但不立即提交结果。
        let permit = client.before_call().await.unwrap();
        assert!(permit.half_open);

        // 在第一个探测结束前，第二个调用会被明确拒绝。
        assert!(matches!(
            client.before_call().await,
            Err(ClientError::HalfOpenBusy)
        ));

        client.after_call(permit, CallOutcome::Success).await;
        assert_eq!(client.status().await, CircuitStatus::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn failed_half_open_probe_reopens_circuit() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Unavailable]));
        let client = ResilientClient::new(api, circuit_config()).unwrap();

        assert!(client.call("first").await.is_err());
        assert!(client.call("second").await.is_err());
        tokio::time::advance(Duration::from_millis(50)).await;

        let permit = client.before_call().await.unwrap();
        assert!(permit.half_open);
        client.after_call(permit, CallOutcome::Failure).await;

        assert_eq!(client.status().await, CircuitStatus::Open);
    }

    #[tokio::test(start_paused = true)]
    async fn stale_result_cannot_change_new_generation() {
        let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Success]));
        let client = ResilientClient::new(api, circuit_config()).unwrap();

        // 直接取得两个 Closed 代次 0 的许可，模拟两个并发调用。
        let first = client.before_call().await.unwrap();
        let second = client.before_call().await.unwrap();

        client.after_call(first, CallOutcome::Failure).await;
        client.after_call(second, CallOutcome::Failure).await;
        assert_eq!(client.status().await, CircuitStatus::Open);

        // 再构造一个旧代次结果；它不能关闭或覆盖 Open。
        let stale = CallPermit {
            half_open: false,
            generation: 0,
        };
        client.after_call(stale, CallOutcome::Success).await;
        assert_eq!(client.status().await, CircuitStatus::Open);
    }
}
