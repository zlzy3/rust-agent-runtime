use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolArguments {
    pub query: String,
    pub limit: usize,
}

#[derive(Debug, Error)]
pub enum OutputError {
    #[error("模型动作 JSON 无效：{0}")]
    Json(#[from] serde_json::Error),

    #[error("响应消息不能为空")]
    EmptyMessage,

    #[error("只允许 search 工具，收到 {0}")]
    UnknownTool(String),

    #[error("search query 不能为空")]
    EmptyQuery,

    #[error("search limit 必须在 1..=5")]
    InvalidLimit,
}

pub fn parse_action(text: &str) -> Result<ModelAction, OutputError> {
    let action: ModelAction = serde_json::from_str(text)?;

    match &action {
        ModelAction::Respond { message } if message.trim().is_empty() => {
            Err(OutputError::EmptyMessage)
        }
        ModelAction::CallTool { name, .. } if name != "search" => {
            Err(OutputError::UnknownTool(name.clone()))
        }
        ModelAction::CallTool { arguments, .. } if arguments.query.trim().is_empty() => {
            Err(OutputError::EmptyQuery)
        }
        ModelAction::CallTool { arguments, .. } if !(1..=5).contains(&arguments.limit) => {
            Err(OutputError::InvalidLimit)
        }
        _ => Ok(action),
    }
}

#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("模型 Provider 暂时不可用")]
    Unavailable,
}

pub struct CompletionRequest {
    pub prompt: String,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError>;
}

pub struct MockProvider;

#[async_trait]
impl ModelProvider for MockProvider {
    async fn complete(&self, request: CompletionRequest) -> Result<String, ProviderError> {
        if request.prompt.contains("sqlite recovery") {
            Ok(r#"{"action":"call_tool","name":"search","arguments":{"query":"sqlite recovery","limit":2}}"#.to_owned())
        } else if request.prompt.contains("rust async") {
            Ok(r#"{"action":"call_tool","name":"search","arguments":{"query":"rust async","limit":2}}"#.to_owned())
        } else {
            Ok(r#"{"action":"respond","message":"无需调用工具"}"#.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_json_and_unknown_tool_are_rejected() {
        assert!(matches!(
            parse_action("not json"),
            Err(OutputError::Json(_))
        ));

        let unknown =
            r#"{"action":"call_tool","name":"delete","arguments":{"query":"x","limit":1}}"#;
        assert!(matches!(
            parse_action(unknown),
            Err(OutputError::UnknownTool(name)) if name == "delete"
        ));
    }
}
