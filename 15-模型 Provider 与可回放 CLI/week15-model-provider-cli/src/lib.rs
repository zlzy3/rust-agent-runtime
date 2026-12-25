use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Mutex;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ModelAction {
    Respond {
        message: String,
    },
    CallTool {
        name: String,
        arguments: ToolArguments,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolArguments {
    pub query: String,
    pub limit: u32,
}

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("原始模型输出超过 {max} 字符")]
    OutputTooLarge { max: usize },

    #[error("模型输出不是合法动作 JSON：{0}")]
    Json(#[from] serde_json::Error),

    #[error("响应消息不能为空")]
    EmptyMessage,

    #[error("响应消息超过 {max} 字符")]
    MessageTooLong { max: usize },

    #[error("未知工具：{0}")]
    UnknownTool(String),

    #[error("检索 query 不能为空")]
    EmptyQuery,

    #[error("检索 limit 必须在 1..=10")]
    InvalidLimit,
}

pub fn parse_output(
    text: &str,
    max_output_chars: usize,
    max_message_chars: usize,
) -> Result<ModelAction, OutputError> {
    if text.chars().count() > max_output_chars {
        return Err(OutputError::OutputTooLarge {
            max: max_output_chars,
        });
    }

    let action: ModelAction = serde_json::from_str(text)?;

    match &action {
        ModelAction::Respond { message } => {
            if message.trim().is_empty() {
                return Err(OutputError::EmptyMessage);
            }

            if message.chars().count() > max_message_chars {
                return Err(OutputError::MessageTooLong {
                    max: max_message_chars,
                });
            }
        }
        ModelAction::CallTool { name, arguments } => {
            if name != "search" {
                return Err(OutputError::UnknownTool(name.clone()));
            }

            if arguments.query.trim().is_empty() {
                return Err(OutputError::EmptyQuery);
            }

            if !(1..=10).contains(&arguments.limit) {
                return Err(OutputError::InvalidLimit);
            }
        }
    }

    Ok(action)
}

#[derive(Clone, Debug)]
pub struct CompletionRequest {
    pub prompt: String,
    pub timeout: Duration,
}

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("Provider 暂时不可用")]
    Unavailable,

    #[error("Provider 调用超时")]
    Timeout,

    #[error("Provider 返回 HTTP {0}")]
    HttpStatus(u16),

    #[error("Provider 响应结构无效：{0}")]
    InvalidResponse(String),

    #[error("回放请求不匹配：{0}")]
    ReplayMismatch(String),

    #[error("回放日志已经耗尽")]
    ReplayExhausted,
}

impl ProviderError {
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Unavailable | Self::Timeout => true,
            Self::HttpStatus(status) => *status == 429 || *status >= 500,
            Self::InvalidResponse(_) | Self::ReplayMismatch(_) | Self::ReplayExhausted => false,
        }
    }
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError>;

    fn name(&self) -> &'static str;
}

#[derive(Clone, Debug)]
pub enum MockEvent {
    Text(String),
    Unavailable,
    #[allow(dead_code)]
    Delay {
        duration: Duration,
        text: String,
    },
}

struct MockInner {
    events: Vec<MockEvent>,
    calls: AtomicUsize,
}

#[derive(Clone)]
pub struct MockProvider {
    inner: Arc<MockInner>,
}

impl MockProvider {
    pub fn new(events: Vec<MockEvent>) -> Self {
        assert!(!events.is_empty(), "Mock 至少需要一个事件");
        Self {
            inner: Arc::new(MockInner {
                events,
                calls: AtomicUsize::new(0),
            }),
        }
    }

    pub fn calls(&self) -> usize {
        self.inner.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ModelProvider for MockProvider {
    async fn complete(&self, _request: CompletionRequest) -> Result<String, ProviderError> {
        let index = self.inner.calls.fetch_add(1, Ordering::SeqCst);
        let event = self.inner.events[index.min(self.inner.events.len() - 1)].clone();

        match event {
            MockEvent::Text(text) => Ok(text),
            MockEvent::Unavailable => Err(ProviderError::Unavailable),
            MockEvent::Delay { duration, text } => {
                tokio::time::sleep(duration).await;
                Ok(text)
            }
        }
    }

    fn name(&self) -> &'static str {
        "mock"
    }
}

#[derive(Serialize)]
struct HttpRequest<'a> {
    model: &'a str,
    messages: Vec<HttpMessage<'a>>,
}

#[derive(Serialize)]
struct HttpMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct HttpResponse {
    choices: Vec<HttpChoice>,
}

#[derive(Deserialize)]
struct HttpChoice {
    message: HttpResponseMessage,
}

#[derive(Deserialize)]
struct HttpResponseMessage {
    content: String,
}

pub struct HttpProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl HttpProvider {
    pub fn new(base_url: String, api_key: String, model: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            base_url,
            api_key,
            model,
        }
    }
}

#[async_trait]
impl ModelProvider for HttpProvider {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let body = HttpRequest {
            model: &self.model,
            messages: vec![
                HttpMessage {
                    role: "system",
                    content: "Return only one JSON action: respond or call_tool(search).",
                },
                HttpMessage {
                    role: "user",
                    content: &request.prompt,
                },
            ],
        };

        let response = self
            .client
            .post(url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;

        let status = response.status();
        if !status.is_success() {
            return Err(ProviderError::HttpStatus(status.as_u16()));
        }

        let body: HttpResponse = response
            .json()
            .await
            .map_err(|error| ProviderError::InvalidResponse(error.to_string()))?;

        body.choices
            .into_iter()
            .next()
            .map(|choice| choice.message.content)
            .ok_or_else(|| ProviderError::InvalidResponse("choices 为空".to_owned()))
    }

    fn name(&self) -> &'static str {
        "http"
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "outcome", content = "data", rename_all = "snake_case")]
pub enum RecordedOutcome {
    Text(String),
    Unavailable,
    Timeout,
    HttpStatus(u16),
    InvalidResponse(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RecordedCall {
    pub sequence: u64,
    pub prompt: String,
    pub timeout_ms: u64,
    pub result: RecordedOutcome,
}

impl RecordedOutcome {
    fn from_error(error: &ProviderError) -> Self {
        match error {
            ProviderError::Unavailable => Self::Unavailable,
            ProviderError::Timeout => Self::Timeout,
            ProviderError::HttpStatus(status) => Self::HttpStatus(*status),
            ProviderError::InvalidResponse(message) => Self::InvalidResponse(message.clone()),
            other => Self::InvalidResponse(other.to_string()),
        }
    }

    fn into_result(self) -> Result<String, ProviderError> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Unavailable => Err(ProviderError::Unavailable),
            Self::Timeout => Err(ProviderError::Timeout),
            Self::HttpStatus(status) => Err(ProviderError::HttpStatus(status)),
            Self::InvalidResponse(message) => Err(ProviderError::InvalidResponse(message)),
        }
    }
}

pub struct RecordingProvider<P> {
    inner: P,
    journal: Arc<Mutex<Vec<RecordedCall>>>,
}

impl<P> RecordingProvider<P> {
    pub fn new(inner: P, journal: Arc<Mutex<Vec<RecordedCall>>>) -> Self {
        Self { inner, journal }
    }
}

#[async_trait]
impl<P: ModelProvider> ModelProvider for RecordingProvider<P> {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError> {
        let prompt = request.prompt.clone();
        let timeout = request.timeout;
        let timed = tokio::time::timeout(timeout, self.inner.complete(request)).await;

        let (result, response) = match timed {
            Ok(Ok(text)) => (RecordedOutcome::Text(text.clone()), Ok(text)),
            Ok(Err(error)) => {
                let result = RecordedOutcome::from_error(&error);
                (result, Err(error))
            }
            Err(_) => (RecordedOutcome::Timeout, Err(ProviderError::Timeout)),
        };

        let mut journal = self.journal.lock().await;
        let sequence = journal.len() as u64 + 1;
        journal.push(RecordedCall {
            sequence,
            prompt,
            timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            result,
        });
        drop(journal);

        response
    }

    fn name(&self) -> &'static str {
        "recording"
    }
}

struct ReplayState {
    calls: VecDeque<RecordedCall>,
    next_sequence: u64,
}

#[derive(Clone)]
pub struct ReplayProvider {
    state: Arc<Mutex<ReplayState>>,
}

impl ReplayProvider {
    pub fn new(calls: Vec<RecordedCall>) -> Self {
        Self {
            state: Arc::new(Mutex::new(ReplayState {
                calls: calls.into(),
                next_sequence: 1,
            })),
        }
    }

    pub async fn remaining(&self) -> usize {
        self.state.lock().await.calls.len()
    }
}

#[async_trait]
impl ModelProvider for ReplayProvider {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError> {
        let mut state = self.state.lock().await;
        let call = state
            .calls
            .pop_front()
            .ok_or(ProviderError::ReplayExhausted)?;

        if call.sequence != state.next_sequence {
            return Err(ProviderError::ReplayMismatch("调用顺序不一致".to_owned()));
        }
        state.next_sequence += 1;

        if call.prompt != request.prompt {
            return Err(ProviderError::ReplayMismatch("prompt 不一致".to_owned()));
        }

        let timeout_ms = request.timeout.as_millis().min(u128::from(u64::MAX)) as u64;
        if call.timeout_ms != timeout_ms {
            return Err(ProviderError::ReplayMismatch("timeout 不一致".to_owned()));
        }

        call.result.into_result()
    }

    fn name(&self) -> &'static str {
        "replay"
    }
}

#[derive(Serialize, Deserialize)]
struct JournalFile {
    version: u32,
    calls: Vec<RecordedCall>,
}

#[derive(Debug, Error)]
pub enum JournalError {
    #[error("不支持的日志版本 {0}")]
    UnsupportedVersion(u32),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub fn save_journal(path: impl AsRef<Path>, calls: &[RecordedCall]) -> Result<(), JournalError> {
    let file = JournalFile {
        version: 1,
        calls: calls.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file)?;
    std::fs::write(path, text)?;
    Ok(())
}

pub fn load_journal(path: impl AsRef<Path>) -> Result<Vec<RecordedCall>, JournalError> {
    let text = std::fs::read_to_string(path)?;
    let file: JournalFile = serde_json::from_str(&text)?;

    if file.version != 1 {
        return Err(JournalError::UnsupportedVersion(file.version));
    }

    Ok(file.calls)
}

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub timeout: Duration,
    pub max_provider_calls: u32,
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub max_output_chars: usize,
    pub max_message_chars: usize,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("timeout、调用预算、输出限制必须大于 0，max_delay 不能小于 base_delay")]
    Invalid,
}

impl AgentConfig {
    pub fn validate(self) -> Result<Self, ConfigError> {
        if self.timeout.is_zero()
            || self.max_provider_calls == 0
            || self.max_output_chars == 0
            || self.max_message_chars == 0
            || self.max_delay < self.base_delay
        {
            return Err(ConfigError::Invalid);
        }

        Ok(self)
    }
}

fn retry_delay(config: &AgentConfig, retry_index: u32) -> Duration {
    let factor = 1_u32.checked_shl(retry_index).unwrap_or(u32::MAX);
    config
        .base_delay
        .saturating_mul(factor)
        .min(config.max_delay)
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("prompt 不能为空")]
    EmptyPrompt,

    #[error("Provider 调用预算 {max_provider_calls} 已耗尽")]
    BudgetExhausted { max_provider_calls: u32 },

    #[error(transparent)]
    Provider(#[from] ProviderError),

    #[error(transparent)]
    InvalidOutput(#[from] OutputError),
}

pub struct Agent {
    provider: Arc<dyn ModelProvider>,
    config: AgentConfig,
}

#[derive(Debug, Eq, PartialEq)]
pub struct RunReport {
    pub action: ModelAction,
    pub provider_calls: u32,
    pub retries: u32,
}

impl Agent {
    pub fn new(provider: Arc<dyn ModelProvider>, config: AgentConfig) -> Result<Self, ConfigError> {
        Ok(Self {
            provider,
            config: config.validate()?,
        })
    }

    pub async fn run(&self, prompt: &str) -> Result<RunReport, AgentError> {
        if prompt.trim().is_empty() {
            return Err(AgentError::EmptyPrompt);
        }

        let mut provider_calls = 0;
        let mut retries = 0;

        loop {
            if provider_calls >= self.config.max_provider_calls {
                return Err(AgentError::BudgetExhausted {
                    max_provider_calls: self.config.max_provider_calls,
                });
            }

            provider_calls += 1;
            let request = CompletionRequest {
                prompt: prompt.to_owned(),
                timeout: self.config.timeout,
            };

            let (retryable, failure) = match self.provider.complete(request).await {
                Ok(text) => match parse_output(
                    &text,
                    self.config.max_output_chars,
                    self.config.max_message_chars,
                ) {
                    Ok(action) => {
                        return Ok(RunReport {
                            action,
                            provider_calls,
                            retries,
                        });
                    }
                    Err(error) => (true, AgentError::InvalidOutput(error)),
                },
                Err(error) => {
                    let retryable = error.is_retryable();
                    (retryable, AgentError::Provider(error))
                }
            };

            if !retryable || retries >= self.config.max_retries {
                return Err(failure);
            }

            if provider_calls >= self.config.max_provider_calls {
                return Err(AgentError::BudgetExhausted {
                    max_provider_calls: self.config.max_provider_calls,
                });
            }

            let delay = retry_delay(&self.config, retries);
            tokio::time::sleep(delay).await;
            retries += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> AgentConfig {
        AgentConfig {
            timeout: Duration::from_millis(10),
            max_provider_calls: 3,
            max_retries: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
            max_output_chars: 2_000,
            max_message_chars: 100,
        }
    }

    #[test]
    fn action_validation_rejects_bad_json_tool_and_limit() {
        assert!(matches!(
            parse_output("not json", 2_000, 100),
            Err(OutputError::Json(_))
        ));

        let unknown =
            r#"{"action":"call_tool","name":"delete_all","arguments":{"query":"x","limit":1}}"#;
        assert!(matches!(
            parse_output(unknown, 2_000, 100),
            Err(OutputError::UnknownTool(name)) if name == "delete_all"
        ));

        let limit = r#"{"action":"call_tool","name":"search","arguments":{"query":"x","limit":0}}"#;
        assert!(matches!(
            parse_output(limit, 2_000, 100),
            Err(OutputError::InvalidLimit)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn unavailable_is_retried_once() {
        let mock = MockProvider::new(vec![
            MockEvent::Unavailable,
            MockEvent::Text(r#"{"action":"respond","message":"ok"}"#.to_owned()),
        ]);
        let agent = Agent::new(Arc::new(mock.clone()), test_config()).unwrap();

        let report = agent.run("test").await.unwrap();
        assert_eq!(report.provider_calls, 2);
        assert_eq!(report.retries, 1);
        assert_eq!(mock.calls(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn invalid_json_can_be_retried() {
        let mock = MockProvider::new(vec![
            MockEvent::Text("not json".to_owned()),
            MockEvent::Text(r#"{"action":"respond","message":"fixed"}"#.to_owned()),
        ]);
        let agent = Agent::new(Arc::new(mock), test_config()).unwrap();

        let report = agent.run("test").await.unwrap();
        assert_eq!(report.provider_calls, 2);
        assert_eq!(report.retries, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn call_budget_stops_before_all_retries_are_used() {
        let mock = MockProvider::new(vec![MockEvent::Unavailable]);
        let agent = Agent::new(
            Arc::new(mock.clone()),
            AgentConfig {
                max_provider_calls: 1,
                max_retries: 5,
                ..test_config()
            },
        )
        .unwrap();

        assert!(matches!(
            agent.run("test").await,
            Err(AgentError::BudgetExhausted {
                max_provider_calls: 1
            })
        ));
        assert_eq!(mock.calls(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_is_recorded_and_replayed_deterministically() {
        let journal = Arc::new(Mutex::new(Vec::new()));
        let mock = MockProvider::new(vec![
            MockEvent::Delay {
                duration: Duration::from_millis(50),
                text: "too late".to_owned(),
            },
            MockEvent::Text(r#"{"action":"respond","message":"ok"}"#.to_owned()),
        ]);
        let recording = RecordingProvider::new(mock, journal.clone());
        let agent = Agent::new(Arc::new(recording), test_config()).unwrap();

        let recorded = agent.run("timeout-test").await.unwrap();
        let calls = journal.lock().await.clone();

        assert_eq!(calls.len(), 2);
        assert!(matches!(&calls[0].result, RecordedOutcome::Timeout));
        assert!(matches!(&calls[1].result, RecordedOutcome::Text(_)));

        let replay = ReplayProvider::new(calls);
        let replay_handle = replay.clone();
        let replay_agent = Agent::new(Arc::new(replay), test_config()).unwrap();
        let replayed = replay_agent.run("timeout-test").await.unwrap();

        assert_eq!(recorded, replayed);
        assert_eq!(replay_handle.remaining().await, 0);
    }

    #[test]
    fn journal_snapshot_is_stable() {
        let calls = vec![RecordedCall {
            sequence: 1,
            prompt: "snapshot".to_owned(),
            timeout_ms: 10,
            result: RecordedOutcome::Text("raw-json".to_owned()),
        }];

        let value = serde_json::to_value(calls).unwrap();
        assert_eq!(
            value,
            serde_json::json!([{
                "sequence": 1,
                "prompt": "snapshot",
                "timeout_ms": 10,
                "result": {
                    "outcome": "text",
                    "data": "raw-json"
                }
            }])
        );
    }
}
