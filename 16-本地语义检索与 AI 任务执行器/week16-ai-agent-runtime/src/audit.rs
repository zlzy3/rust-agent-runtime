use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEvent {
    pub sequence: u64,
    pub kind: String,
    pub payload: Value,
    pub prev_hash: String,
    pub hash: String,
}

#[derive(Debug, Error)]
pub enum AuditError {
    #[error("审计链无效：{0}")]
    InvalidChain(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub struct AuditLog {
    path: PathBuf,
    head_path: PathBuf,
    events: Vec<AuditEvent>,
    head: Option<String>,
}

#[derive(Serialize)]
struct EventCore<'a> {
    sequence: u64,
    kind: &'a str,
    payload: &'a Value,
    prev_hash: &'a str,
}

fn calculate_hash(
    sequence: u64,
    kind: &str,
    payload: &Value,
    prev_hash: &str,
) -> Result<String, AuditError> {
    let bytes = serde_json::to_vec(&EventCore {
        sequence,
        kind,
        payload,
        prev_hash,
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl AuditLog {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AuditError> {
        let path = path.as_ref().to_path_buf();
        let head_path = path.with_extension("head");
        let mut events = Vec::new();

        if path.exists() {
            for line in std::fs::read_to_string(&path)?
                .lines()
                .filter(|line| !line.is_empty())
            {
                events.push(serde_json::from_str(line)?);
            }
        }

        let head = if head_path.exists() {
            Some(std::fs::read_to_string(&head_path)?.trim().to_owned())
        } else {
            None
        };

        let log = Self {
            path,
            head_path,
            events,
            head,
        };
        log.verify()?;
        Ok(log)
    }

    pub fn append(&mut self, kind: &str, payload: Value) -> Result<(), AuditError> {
        let sequence = self.events.len() as u64 + 1;
        // 新事件连接上一条哈希；首条使用空字符串作为链起点。
        let prev_hash = self.head.clone().unwrap_or_default();
        let hash = calculate_hash(sequence, kind, &payload, &prev_hash)?;

        self.events.push(AuditEvent {
            sequence,
            kind: kind.to_owned(),
            payload,
            prev_hash,
            hash: hash.clone(),
        });
        self.head = Some(hash);
        self.save()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    fn save(&self) -> Result<(), AuditError> {
        let mut text = String::new();
        for event in &self.events {
            text.push_str(&serde_json::to_string(event)?);
            text.push('\n');
        }
        std::fs::write(&self.path, text)?;
        std::fs::write(&self.head_path, self.head.clone().unwrap_or_default())?;
        Ok(())
    }

    pub fn verify(&self) -> Result<(), AuditError> {
        let mut previous = String::new();

        for (index, event) in self.events.iter().enumerate() {
            if event.sequence != index as u64 + 1 || event.prev_hash != previous {
                return Err(AuditError::InvalidChain(format!(
                    "序号或前序哈希错误：{}",
                    index + 1
                )));
            }

            let expected = calculate_hash(
                event.sequence,
                &event.kind,
                &event.payload,
                &event.prev_hash,
            )?;
            if expected != event.hash {
                return Err(AuditError::InvalidChain(format!(
                    "内容哈希错误：{}",
                    index + 1
                )));
            }
            previous = event.hash.clone();
        }

        let actual_head = if previous.is_empty() {
            None
        } else {
            Some(previous)
        };
        if self.head != actual_head {
            return Err(AuditError::InvalidChain("独立 head 不匹配".to_owned()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn modified_payload_fails_verification() {
        let directory = tempfile::tempdir().unwrap();
        let mut log = AuditLog::open(directory.path().join("audit.jsonl")).unwrap();
        log.append("first", json!({"value": 1})).unwrap();
        log.append("second", json!({"value": 2})).unwrap();

        log.events[1].payload = json!({"value": 999});
        assert!(matches!(log.verify(), Err(AuditError::InvalidChain(_))));
    }
}
