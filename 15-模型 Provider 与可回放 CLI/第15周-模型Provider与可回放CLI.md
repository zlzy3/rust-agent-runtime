# 第 15 周：模型 Provider 与可回放 CLI

> 本周目标：定义统一异步模型接口，实现离线 Mock 与真实 HTTP Provider，加入严格结构化输出、调用预算、超时重试、工具参数校验和确定性调用回放。

## 1. 本周要交付什么

项目名：`week15-model-provider-cli`

运行方式：

```bash
# 完整离线演示：Mock 失败一次 → 重试成功 → 保存日志 → 无网络回放
cargo run -- demo

# 使用已保存日志再次回放
cargo run -- replay

# 可选真实 OpenAI 兼容服务，需要环境变量
cargo run -- live "请规划一个 Rust 学习任务"
```

真实模式环境变量：

```text
MODEL_BASE_URL，例如 https://api.openai.com/v1
MODEL_API_KEY
MODEL_NAME，例如 gpt-4o-mini
```

最终能力：

- 使用 async trait 统一 Mock、HTTP、Recording 和 Replay Provider；
- 使用泛型 RecordingProvider 包装任意 Provider；
- 使用 Arc<dyn ModelProvider> 让 Agent 不依赖具体模型公司；
- 使用 serde 标记枚举解析 respond 与 call_tool；
- 拒绝非法 JSON、空响应、未知工具、空查询和非法 limit；
- 限制原始输出与响应消息长度；
- 区分最大 Provider 调用次数与最大重试次数；
- 使用确定性指数退避，不在测试中依赖随机抖动；
- 记录原始成功、错误、HTTP 状态和超时；
- 回放时校验 prompt、超时配置和调用顺序；
- 完整 demo 不需要网络或 API Key。

**本周学习主线：动作协议 → Provider 接口 → Mock/HTTP → 调用记录 → 回放 → 预算与重试 → 端到端一致性。**

---

## 2. 先理解：模型文本不是可执行命令

模型可能返回：

- 合法 JSON，但工具名不存在；
- 合法工具名，但参数缺失；
- 合法参数，但 limit 超出范围；
- Markdown 代码块中的 JSON；
- 完全普通文本；
- 一个超长响应。

本周协议要求模型只返回一个 JSON 对象：

```json
{"action":"respond","message":"已完成"}
```

或：

```json
{"action":"call_tool","name":"search","arguments":{"query":"Rust async","limit":3}}
```

解析和校验分为两步：

1. serde 判断 JSON 结构是否符合 ModelAction；
2. 业务校验判断工具是否允许、参数是否有意义、长度是否合规。

通过这两步只表示“动作合法”，不表示工具已经执行。工具执行留到第 16 周。

---

## 3. 本周练习规则

- 每个知识点先解释目的，再给完整示例和同构填空；
- 每个 `____` 所需名称、规则或 API 都在附近出现；
- 不在 Agent 中写死某个模型公司的 HTTP 字段；
- 不把模型返回字符串直接当成工具名执行；
- 不在真实 Provider 内部偷偷重试，重试由 Agent 统一决策；
- 不把调用预算与重试次数混为一个配置；
- 不用随机抖动破坏确定性回放；
- 不访问真实服务完成测试；
- 不用 clone/unsafe 绕过生命周期或所有权；
- 测试响应、错误顺序和预期调用次数全部由教程提供。

---

## 4. 建立项目

创建 `week15-model-provider-cli`，修改 Cargo.toml：

```toml
[package]
name = "week15-model-provider-cli"
version = "0.1.0"
edition = "2024"

[dependencies]
async-trait = "0.1"
reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
tokio = { version = "1", features = ["macros", "rt-multi-thread", "sync", "time"] }

[dev-dependencies]
tokio = { version = "1", features = ["macros", "rt", "sync", "time", "test-util"] }
```

源文件：

```text
src/lib.rs
src/main.rs
```

lib.rs 保存协议、Provider、回放和 Agent，main.rs 只负责 CLI 组装。

---

## 5. 知识点一：定义结构化动作协议

### 完整示例：serde 标记枚举

在 `src/lib.rs` 中加入：

```rust
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ModelAction {
    Respond { message: String },
    CallTool { name: String, arguments: ToolArguments },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolArguments {
    pub query: String,
    pub limit: u32,
}
```

`tag = "action"` 对应 JSON 中的 action 字段；`rename_all = "snake_case"` 将 CallTool 映射为 call_tool。

ToolArguments 拒绝未声明字段，避免模型悄悄添加调用方尚未理解的参数。

### 完整示例：输出错误

继续加入：

```rust
use thiserror::Error;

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
```

### 代码填空 01：解析并校验动作

继续加入：

```rust
pub fn parse_output(
    text: &str,
    max_output_chars: usize,
    max_message_chars: usize,
) -> Result<ModelAction, OutputError> {
    if text.chars().count() > max_output_chars {
        return Err(OutputError::OutputTooLarge { max: max_output_chars });
    }

    let action: ____ = serde_json::from_str(text)?;

    match &action {
        ModelAction::Respond { message } => {
            if message.trim().is_empty() {
                return Err(OutputError::EmptyMessage);
            }

            if message.chars().count() > max_message_chars {
                return Err(OutputError::MessageTooLong { max: max_message_chars });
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
```

本空填写刚定义的目标类型 `ModelAction`。完整流程是先限制原始文本大小，再解析，再按动作分支校验。Markdown 代码块和普通解释文本都会被 JSON 解析拒绝。

---

## 6. 知识点二：统一异步 Provider 接口

### 完整示例：请求与错误

继续加入：

```rust
use std::time::Duration;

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
```

429 与 5xx 通常可以考虑重试；4xx 请求错误和响应结构错误不会因为简单重试自动修复。

### 代码填空 02：异步 trait

继续加入：

```rust
use async_trait::async_trait;

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ____>;

    fn name(&self) -> &'static str;
}
```

本空填写上一完整示例定义的错误类型 `ProviderError`。Provider 只返回原始文本，不解析 ModelAction，也不执行工具。更换 Provider 时，Agent 的预算和动作校验不变。

---

## 7. 知识点三：实现可编程 Mock Provider

### 完整示例：脚本事件

继续加入：

```rust
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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
```

脚本用尽后重复最后一个事件，便于持续成功或持续失败。

`Delay` 只在超时测试中构造，本周主程序不直接使用；为通过严格 Clippy 检查，在该变体上标注 `#[allow(dead_code)]`。

### 代码填空 03：按调用序号选择事件

继续加入：

```rust
#[async_trait]
impl ModelProvider for MockProvider {
    async fn complete(&self, _request: CompletionRequest) -> Result<String, ProviderError> {
        let index = self.inner.calls.fetch_add(1, Ordering::SeqCst);
        let event = self.inner.events[index.min(self.inner.events.len() - 1)].clone();

        match event {
            MockEvent::Text(text) => Ok(text),
            MockEvent::Unavailable => Err(ProviderError::____),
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
```

本空填写 `Unavailable`。Delay 用于测试 RecordingProvider 的超时控制。

---

## 8. 知识点四：实现真实 OpenAI 兼容 Provider

### 请求与响应只存在于 HTTP 适配器

继续加入：

```rust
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
```

真实服务的 system prompt 要求只返回协议 JSON，但提示词不是安全边界，Agent 仍会完整校验。

### 代码填空 04：发送请求并映射响应

继续加入：

```rust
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
            return Err(ProviderError::____(status.as_u16()));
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
```

本空填写 `HttpStatus`，保留具体状态码供 Agent 判断 429、5xx 或普通 4xx。该 Provider 不内部重试，超时由下一节 RecordingProvider 统一执行。

---

## 9. 知识点五：记录原始 Provider 调用

### 为什么记录原始文本而不是解析后的动作

如果记录解析后的动作，回放会绕过 JSON 解析与业务校验。记录原始文本后，回放仍经过同一 Agent，能验证协议校验和重试决策。

继续加入：

```rust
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
```

### 代码填空 05：泛型 RecordingProvider

继续加入：

```rust
use tokio::sync::Mutex;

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
            Err(_) => (RecordedOutcome::____, Err(ProviderError::Timeout)),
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
```

本空填写 `Timeout`，与 RecordedOutcome 已定义的变体一致。timeout 在 RecordingProvider 内执行，因此超时发生后仍能写入 Timeout 记录；如果先在 Agent 丢弃外层 future，内层可能来不及记录。

---

## 10. 知识点六：实现确定性 ReplayProvider

### 完整示例：回放状态

继续加入：

```rust
use std::collections::VecDeque;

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
```

### 代码填空 06：校验请求并重放结果

继续加入：

```rust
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

        call.result.____()
    }

    fn name(&self) -> &'static str {
        "replay"
    }
}
```

本空调用已定义的结果转换方法 `into_result()`。

Timeout 在回放时立即返回 ProviderError::Timeout，不真实等待原时长；Agent 仍会执行相同的重试判断。回放追求决策确定，不复现真实耗时。

---

## 11. 知识点七：日志保存与加载

继续加入：

```rust
use std::path::Path;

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
```

日志包含模型原始输出，可能包含敏感信息。真实项目需要访问控制、脱敏和保留期限。

---

## 12. 知识点八：调用预算与确定性重试

### 两个配置的区别

- max_provider_calls：本次 Agent run 最多允许几次真实或回放 Provider 调用；
- max_retries：失败后最多再试几次。

如果没有预算限制，理论最大调用次数为 max_retries + 1；实际为二者共同约束。

继续加入：

```rust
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
```

retry_index 为 0 时是第一次重试，延迟为 base_delay；随后按 2、4、8 倍增长并受 max_delay 限制。

### 完整示例：Agent 与错误

继续加入：

```rust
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
```

此 impl 将继续加入 run 方法。

### 代码填空 07：统一执行、校验与重试

继续加入：

```rust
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
                    let retryable = error.____();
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
```

本空调用 ProviderError 已实现的 `is_retryable()`。非法模型输出允许重试，因为下一次生成可能修复 JSON；预算先耗尽时返回 BudgetExhausted，避免继续 sleep。

---

## 13. 编写离线 demo 与 CLI

### 固定配置

在 `src/main.rs` 中加入：

```rust
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use week15_model_provider_cli::{
    Agent, AgentConfig, HttpProvider, MockEvent, MockProvider, RecordingProvider, ReplayProvider,
    load_journal, save_journal,
};

const PROMPT: &str = "请检索 Rust async 的学习资料";
const VALID_TOOL: &str =
    r#"{"action":"call_tool","name":"search","arguments":{"query":"Rust async","limit":3}}"#;

fn config() -> AgentConfig {
    AgentConfig {
        timeout: Duration::from_millis(20),
        max_provider_calls: 4,
        max_retries: 2,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        max_output_chars: 2_000,
        max_message_chars: 500,
    }
}
```

### 完整示例：记录后回放

继续加入：

```rust
async fn demo() -> Result<(), Box<dyn std::error::Error>> {
    let journal = Arc::new(Mutex::new(Vec::new()));
    let mock = MockProvider::new(vec![
        MockEvent::Unavailable,
        MockEvent::Text(VALID_TOOL.to_owned()),
    ]);
    let recording = RecordingProvider::new(mock, journal.clone());
    let agent = Agent::new(Arc::new(recording), config())?;

    let recorded = agent.run(PROMPT).await?;
    save_journal("week15-demo-journal.json", &journal.lock().await)?;

    let replay = ReplayProvider::new(load_journal("week15-demo-journal.json")?);
    let replay_handle = replay.clone();
    let replay_agent = Agent::new(Arc::new(replay), config())?;
    let replayed = replay_agent.run(PROMPT).await?;

    assert_eq!(recorded, replayed);
    assert_eq!(replay_handle.remaining().await, 0);
    assert_eq!(recorded.provider_calls, 2);
    assert_eq!(recorded.retries, 1);

    println!("记录结果：{recorded:#?}");
    println!("回放结果：{replayed:#?}");
    println!("回放校验通过：动作、调用次数和重试次数一致");
    Ok(())
}
```

### 代码填空 08：命令分发

继续加入：

```rust
async fn replay() -> Result<(), Box<dyn std::error::Error>> {
    let provider = ReplayProvider::new(load_journal("week15-demo-journal.json")?);
    let agent = Agent::new(Arc::new(provider), config())?;
    let report = agent.run(PROMPT).await?;
    println!("{report:#?}");
    Ok(())
}

async fn live(prompt: &str) -> Result<(), Box<dyn std::error::Error>> {
    let provider = HttpProvider::new(
        std::env::var("MODEL_BASE_URL")?,
        std::env::var("MODEL_API_KEY")?,
        std::env::var("MODEL_NAME")?,
    );
    let journal = Arc::new(Mutex::new(Vec::new()));
    let recording = RecordingProvider::new(provider, journal.clone());
    let agent = Agent::new(Arc::new(recording), config())?;

    let result = agent.run(prompt).await;
    save_journal("week15-live-journal.json", &journal.lock().await)?;
    println!("{:#?}", result?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    match args.get(1).map(String::as_str).unwrap_or("demo") {
        "demo" => demo().await?,
        "replay" => ____().await?,
        "live" => {
            let prompt = args.get(2).expect("live 需要 prompt");
            live(prompt).await?;
        }
        _ => eprintln!("用法：demo | replay | live <prompt>"),
    }

    Ok(())
}
```

本空填写刚定义的异步函数 `replay`。live 即使 Agent 返回错误也先保存已经发生的调用，再向上传播错误。

---

## 14. 测试一：结构化输出与工具校验

在 `src/lib.rs` 末尾加入：

```rust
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
}
```

非法 JSON、未知工具和 limit=0 都在执行任何工具之前被拒绝。

---

## 15. 测试二：失败重试与调用预算

### 临时错误后成功

继续在同一测试模块末尾、最后一个 `}` 之前加入：

```rust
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
```

### 非法 JSON 可以重试

继续加入：

```rust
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
```

### 预算优先于剩余重试次数

继续加入：

```rust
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
```

虽然允许 5 次重试，但预算只有 1 次调用，因此不会再次访问 Provider。

---

## 16. 测试三：超时记录与无网络回放

继续加入：

```rust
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
```

录制时第一次调用因 50ms 延迟超过 10ms 超时而失败，第二次成功；回放立即返回记录的 Timeout，再执行相同重试。

---

## 17. 测试四：日志 JSON 快照

继续加入：

```rust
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
```

快照固定日志协议。如果字段或 serde 标记发生变化，测试会提醒评估旧日志兼容性，而不是无意识地破坏回放。

---

## 18. 算法、不变量与复杂度

### 输出校验不变量

- 模型输出必须是单个合法 JSON 动作；
- respond 消息非空且不超过长度限制；
- call_tool 当前只允许 search；
- search query 非空；
- search limit 必须在 1..=10；
- 未声明的 arguments 字段被拒绝；
- 校验通过不等于工具已执行；
- Provider 不直接执行工具。

### 预算与重试不变量

- 每次 Provider complete 前消耗一次调用预算；
- 调用次数不超过 max_provider_calls；
- retries 不超过 max_retries；
- 429、5xx、Unavailable 和 Timeout 可重试；
- 普通 4xx、ReplayMismatch 和 ReplayExhausted 不重试；
- 非法模型输出可以重试；
- 成功立即返回，不消耗剩余预算；
- 重试延迟确定且受 max_delay 限制。

### 回放不变量

- 记录原始文本与错误，不记录已解析动作；
- 调用 sequence 从 1 开始连续增长；
- 回放按记录顺序弹出；
- prompt 与 timeout 必须一致；
- 回放不访问网络；
- 回放 Timeout 不真实等待；
- 成功回放后 remaining 应为 0；
- 记录与回放 RunReport 应一致。

### 复杂度

设一次 run 的 Provider 调用数为 \(c\)，原始输出总长度为 \(b\)：

- 调用与重试控制：\(O(c)\)；
- JSON 解析与校验：约 \(O(b)\)；
- 记录日志：\(O(c+b)\)；
- 回放请求校验与结果返回：\(O(c+b)\)；
- 内存主要受日志原文、批量输出和 Provider 响应大小影响；
- 指数退避影响时间，不增加算法调用次数。

---

## 19. 常见误区检查

### “模型按提示词返回 JSON 是否就足够？”

不够。提示词只是约定，仍必须解析、限制大小、校验工具和参数。

### “为什么非法 JSON 可以重试，而 HTTP 400 不重试？”

非法 JSON 可能由生成波动造成，再次生成可能修复；HTTP 400 通常表示请求本身错误，需要修改请求。

### “为什么回放要记录错误？”

只记录成功会跳过失败与重试，无法复现调用次数、预算消耗和退避路径。

### “回放结果一致是否等于真实模型确定？”

不等于。回放只保证相同日志下决策一致；真实模型仍可能因版本、温度和服务变化产生不同输出。

### “动态分发是否让核心逻辑难以测试？”

不会。Agent 只依赖 trait，测试使用 Mock；RecordingProvider 泛型保留包装复用，CLI 再用 trait object 统一不同分支。

### “动作合法后能否直接执行？”

还需要权限、资源限制、用户确认和具体工具安全校验。本周仅完成协议与基础参数验证。

---

## 20. 本周语法与项目功能对应

| Rust 能力 | 本周项目用途 |
|---|---|
| `async_trait` | 统一异步模型接口 |
| 泛型 `RecordingProvider<P>` | 包装任意 Provider |
| `Arc<dyn ModelProvider>` | Agent 动态选择 Provider |
| serde 标记枚举 | respond / call_tool 协议 |
| `deny_unknown_fields` | 拒绝未声明工具参数 |
| tokio timeout | 限制 Provider 调用时间 |
| VecDeque | 按顺序回放调用 |
| Tokio Mutex | 共享日志与回放状态 |
| serde_json Value 快照 | 固定日志格式 |
| Duration 饱和运算 | 确定性指数退避 |
| thiserror | 区分输出、Provider、预算与日志错误 |

---

## 21. 本周验收清单

### 功能与协议

- [ ] 所有 `____` 均已补全；
- [ ] demo 无网络、无密钥可完整运行；
- [ ] 第一次 Unavailable 后第二次成功；
- [ ] 记录与回放动作、调用次数、重试次数一致；
- [ ] 回放结束后 remaining 为 0；
- [ ] 非法 JSON 被拒绝；
- [ ] 未知工具被拒绝；
- [ ] 空 query 与非法 limit 被拒绝；
- [ ] 超时能记录并重放；
- [ ] live 不修改 Agent 核心逻辑。

### Rust 与算法知识

- [ ] 能解释 Provider 与 Agent 的职责边界；
- [ ] 能解释为什么记录原始文本而不是解析后动作；
- [ ] 能区分调用预算与最大重试次数；
- [ ] 能写出最大调用次数的共同约束；
- [ ] 能说明哪些错误可重试；
- [ ] 能解释为什么回放要校验 prompt 与 timeout；
- [ ] 能说明回放 Timeout 为什么不需要真实等待；
- [ ] 能说明动作合法不等于可以直接执行。

### 工程验收

- [ ] `cargo test` 的 6 项测试全部通过；
- [ ] `cargo run -- demo` 输出一致报告；
- [ ] `cargo run -- replay` 可复用日志；
- [ ] `cargo fmt --check` 通过；
- [ ] `cargo clippy --all-targets -- -D warnings` 通过；
- [ ] 测试不依赖真实模型服务；
- [ ] 没有为通过测试跳过 JSON 或工具校验；
- [ ] 没有在 Provider 内隐藏额外重试；
- [ ] 没有把回放一致性声称为真实模型确定性；
- [ ] 没有提交 API Key 或敏感日志。

---

## 22. 最终交付物

```text
week15-model-provider-cli/
├── Cargo.toml
├── src/
│   ├── lib.rs
│   └── main.rs
├── week15-demo-journal.json   # demo 生成
└── week15-live-journal.json   # live 运行后生成
```

下一周将整合任务调度、恢复、审计、模型 Provider、工具执行和本地语义检索，完成最终 AI 任务执行器，并加入余弦相似度、Top-K 和可选 MMR。
