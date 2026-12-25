use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::PathBuf;
use thiserror::Error;

pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AuditRecord {
    pub sequence: u64,
    pub actor: String,
    pub action: String,
    pub task_id: String,
    pub payload: String,
    pub previous_hash: String,
    pub hash: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChainHead {
    pub sequence: u64,
    pub hash: String,
}

#[derive(Debug, Error)]
pub enum AuditError {
    #[error("字段 {0} 不能为空")]
    EmptyField(&'static str),

    #[error("第 {index} 条序号应为 {expected}，实际为 {actual}")]
    SequenceMismatch {
        index: usize,
        expected: u64,
        actual: u64,
    },

    #[error("序号 {sequence} 的 previous_hash 不匹配")]
    PreviousHashMismatch { sequence: u64 },

    #[error("序号 {sequence} 的内容哈希不匹配")]
    HashMismatch { sequence: u64 },

    #[error("日志末尾与独立链头不匹配")]
    HeadMismatch,

    #[error("日志非空，但独立链头不存在")]
    MissingHead,

    #[error("第 {line} 行 JSON 无效：{message}")]
    InvalidJsonLine { line: usize, message: String },

    #[error("head 文件无效：{0}")]
    InvalidHead(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn update_field(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

impl AuditRecord {
    pub fn calculated_hash(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"rust-agent-audit-v1");
        hasher.update(self.sequence.to_be_bytes());

        update_field(&mut hasher, self.actor.as_bytes());
        update_field(&mut hasher, self.action.as_bytes());
        update_field(&mut hasher, self.task_id.as_bytes());
        update_field(&mut hasher, self.payload.as_bytes());
        update_field(&mut hasher, self.previous_hash.as_bytes());

        hex::encode(hasher.finalize())
    }
}

impl AuditRecord {
    pub fn new(
        sequence: u64,
        actor: &str,
        action: &str,
        task_id: &str,
        payload: &str,
        previous_hash: String,
    ) -> Result<Self, AuditError> {
        for (name, value) in [("actor", actor), ("action", action), ("task_id", task_id)] {
            if value.trim().is_empty() {
                return Err(AuditError::EmptyField(name));
            }
        }

        let mut record = Self {
            sequence,
            actor: actor.to_owned(),
            action: action.to_owned(),
            task_id: task_id.to_owned(),
            payload: payload.to_owned(),
            previous_hash,
            hash: String::new(),
        };

        record.hash = record.calculated_hash();
        Ok(record)
    }
}

impl ChainHead {
    pub fn from_records(records: &[AuditRecord]) -> Self {
        match records.last() {
            Some(last) => Self {
                sequence: last.sequence,
                hash: last.hash.clone(),
            },
            None => Self {
                sequence: 0,
                hash: GENESIS_HASH.to_owned(),
            },
        }
    }
}

pub fn verify_records(records: &[AuditRecord]) -> Result<(), AuditError> {
    let mut expected_previous = GENESIS_HASH.to_owned();

    for (index, record) in records.iter().enumerate() {
        let expected_sequence = (index + 1) as u64;

        if record.sequence != expected_sequence {
            return Err(AuditError::SequenceMismatch {
                index,
                expected: expected_sequence,
                actual: record.sequence,
            });
        }

        if record.previous_hash != expected_previous {
            return Err(AuditError::PreviousHashMismatch {
                sequence: record.sequence,
            });
        }

        if record.hash != record.calculated_hash() {
            return Err(AuditError::HashMismatch {
                sequence: record.sequence,
            });
        }

        expected_previous = record.hash.clone();
    }

    Ok(())
}

pub fn verify_chain(
    records: &[AuditRecord],
    saved_head: Option<&ChainHead>,
) -> Result<(), AuditError> {
    verify_records(records)?;

    match saved_head {
        Some(head) => {
            let expected = ChainHead::from_records(records);

            if head != &expected {
                return Err(AuditError::HeadMismatch);
            }
        }
        None if !records.is_empty() => return Err(AuditError::MissingHead),
        None => {}
    }

    Ok(())
}

pub struct AuditLog {
    path: PathBuf,
}

impl AuditLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn head_path(&self) -> PathBuf {
        let mut value = self.path.as_os_str().to_owned();
        value.push(".head");
        PathBuf::from(value)
    }

    pub fn read_records(&self) -> Result<Vec<AuditRecord>, AuditError> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };

        let mut records = Vec::new();

        for (index, line) in BufReader::new(file).lines().enumerate() {
            let line_number = index + 1;
            let line = line?;
            let record =
                serde_json::from_str(&line).map_err(|error| AuditError::InvalidJsonLine {
                    line: line_number,
                    message: error.to_string(),
                })?;
            records.push(record);
        }

        Ok(records)
    }
}

impl AuditLog {
    fn read_head(&self) -> Result<Option<ChainHead>, AuditError> {
        let text = match std::fs::read_to_string(self.head_path()) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };

        let head = serde_json::from_str(&text)
            .map_err(|error| AuditError::InvalidHead(error.to_string()))?;
        Ok(Some(head))
    }

    pub fn read_verified(&self) -> Result<Vec<AuditRecord>, AuditError> {
        let records = self.read_records()?;
        let head = self.read_head()?;
        verify_chain(&records, head.as_ref())?;
        Ok(records)
    }
}

impl AuditLog {
    fn write_head(&self, head: &ChainHead) -> Result<(), AuditError> {
        let text = serde_json::to_string(head)
            .map_err(|error| AuditError::InvalidHead(error.to_string()))?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(self.head_path())?;

        file.write_all(text.as_bytes())?;
        file.sync_data()?;
        Ok(())
    }
}

impl AuditLog {
    pub fn append(
        &self,
        actor: &str,
        action: &str,
        task_id: &str,
        payload: &str,
    ) -> Result<AuditRecord, AuditError> {
        // 已损坏的链不能继续追加。
        let records = self.read_verified()?;
        let previous = ChainHead::from_records(&records);
        let record = AuditRecord::new(
            previous.sequence + 1,
            actor,
            action,
            task_id,
            payload,
            previous.hash,
        )?;

        let mut line =
            serde_json::to_string(&record).map_err(|error| AuditError::InvalidJsonLine {
                line: record.sequence as usize,
                message: error.to_string(),
            })?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        file.sync_data()?;

        self.write_head(&ChainHead {
            sequence: record.sequence,
            hash: record.hash.clone(),
        })?;
        Ok(record)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TaskReplay {
    pub task_id: String,
    pub operations: Vec<String>,
}

pub fn replay(records: &[AuditRecord]) -> Result<Vec<TaskReplay>, AuditError> {
    verify_records(records)?;
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for record in records {
        grouped
            .entry(record.task_id.clone())
            .or_default()
            .push(format!("{}:{}", record.action, record.payload));
    }

    Ok(grouped
        .into_iter()
        .map(|(task_id, operations)| TaskReplay {
            task_id,
            operations,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_records() -> Vec<AuditRecord> {
        let mut records = Vec::new();

        for (actor, action, payload) in [
            ("alice", "task.created", "created"),
            ("bob", "task.started", "running"),
            ("alice", "task.finished", "succeeded"),
        ] {
            let head = ChainHead::from_records(&records);
            records.push(
                AuditRecord::new(
                    head.sequence + 1,
                    actor,
                    action,
                    "task-001",
                    payload,
                    head.hash,
                )
                .unwrap(),
            );
        }

        records
    }

    #[test]
    fn empty_and_single_record_chains_verify() {
        verify_records(&[]).unwrap();
        verify_chain(&[], None).unwrap();

        let records = sample_records();
        verify_records(&records[..1]).unwrap();
        let single_head = ChainHead::from_records(&records[..1]);
        verify_chain(&records[..1], Some(&single_head)).unwrap();
        assert_eq!(records[0].sequence, 1);
        assert_eq!(records[0].previous_hash, GENESIS_HASH);
    }

    #[test]
    fn file_append_read_and_replay_are_deterministic() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("audit.jsonl");
        let log = AuditLog::new(path.clone());

        log.append("alice", "task.created", "task-b", "created")
            .unwrap();
        log.append("bob", "task.started", "task-a", "running")
            .unwrap();
        log.append("alice", "task.finished", "task-a", "done")
            .unwrap();

        let records = log.read_verified().unwrap();
        let replayed = replay(&records).unwrap();

        assert_eq!(records.len(), 3);
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0].task_id, "task-a");
        assert_eq!(replayed[1].task_id, "task-b");
        assert_eq!(replayed[0].operations.len(), 2);
    }

    #[test]
    fn modifying_payload_is_detected() {
        let mut records = sample_records();
        records[1].payload = "tampered".to_owned();

        assert!(matches!(
            verify_records(&records),
            Err(AuditError::HashMismatch { sequence: 2 })
        ));
    }

    #[test]
    fn deleting_middle_record_is_detected() {
        let mut records = sample_records();
        records.remove(1);

        assert!(matches!(
            verify_records(&records),
            Err(AuditError::SequenceMismatch {
                expected: 2,
                actual: 3,
                ..
            })
        ));
    }

    #[test]
    fn swapping_records_is_detected() {
        let mut records = sample_records();
        records.swap(0, 1);

        assert!(matches!(
            verify_records(&records),
            Err(AuditError::SequenceMismatch { .. })
        ));
    }

    #[test]
    fn truncation_needs_saved_head_to_be_detected() {
        let original = sample_records();
        let saved_head = ChainHead::from_records(&original);
        let truncated = original[..2].to_vec();

        // 没有外部链头时，剩余两条仍是合法前缀。
        verify_records(&truncated).unwrap();

        assert!(matches!(
            verify_chain(&truncated, Some(&saved_head)),
            Err(AuditError::HeadMismatch)
        ));
    }

    #[test]
    fn nonempty_log_without_head_is_rejected() {
        let records = sample_records();

        assert!(matches!(
            verify_chain(&records, None),
            Err(AuditError::MissingHead)
        ));
    }

    #[test]
    fn arbitrary_valid_records_round_trip() {
        use proptest::prelude::*;

        proptest!(|(
            actor in "[a-z]{1,12}",
            action in "[a-z.]{1,20}",
            task_id in "[a-z0-9-]{1,16}",
            payload in ".*",
        )| {
            let record = AuditRecord::new(
                1,
                &actor,
                &action,
                &task_id,
                &payload,
                GENESIS_HASH.to_owned(),
            ).unwrap();

            let json = serde_json::to_string(&record).unwrap();
            let decoded: AuditRecord = serde_json::from_str(&json).unwrap();

            prop_assert_eq!(&decoded, &record);
            prop_assert_eq!(decoded.calculated_hash(), record.hash);
        });
    }
}
