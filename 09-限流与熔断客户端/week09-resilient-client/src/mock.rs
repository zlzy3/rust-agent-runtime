use async_trait::async_trait;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::client::{ModelApi, ModelError};

#[derive(Clone, Copy)]
pub enum MockResponse {
    Success,
    Unavailable,
    #[allow(dead_code)]
    DelaySuccess(Duration),
}

pub struct MockModelApi {
    script: Vec<MockResponse>,
    calls: AtomicUsize,
}

impl MockModelApi {
    pub fn new(script: Vec<MockResponse>) -> Self {
        assert!(!script.is_empty(), "Mock 至少需要一个响应");
        Self {
            script,
            calls: AtomicUsize::new(0),
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ModelApi for MockModelApi {
    async fn generate(&self, prompt: &str) -> Result<String, ModelError> {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let response = self.script[index.min(self.script.len() - 1)];

        match response {
            MockResponse::Success => Ok(format!("mock: {prompt}")),
            MockResponse::Unavailable => Err(ModelError::Unavailable),
            MockResponse::DelaySuccess(delay) => {
                tokio::time::sleep(delay).await;
                Ok(format!("delayed mock: {prompt}"))
            }
        }
    }
}
