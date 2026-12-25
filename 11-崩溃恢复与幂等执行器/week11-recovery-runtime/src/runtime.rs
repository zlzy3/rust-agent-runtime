use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    pub fn new(value: impl Into<String>) -> Result<Self, RuntimeError> {
        let value = value.into();

        if value.trim().is_empty() {
            return Err(RuntimeError::EmptyKey);
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug)]
pub struct ExecuteRequest {
    pub key: IdempotencyKey,
    pub input: String,
}

impl ExecuteRequest {
    pub fn new(key: &str, input: &str) -> Result<Self, RuntimeError> {
        Ok(Self {
            key: IdempotencyKey::new(key)?,
            input: input.to_owned(),
        })
    }
}

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CrashPoint {
    BeforeClaimCommit,
    AfterClaimCommit,
    BeforeResultCommit,
    AfterResultCommit,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("幂等键不能为空")]
    EmptyKey,

    #[error("相同幂等键不能用于不同输入")]
    KeyConflict,

    #[error("任务仍处于 Running，请先执行启动恢复")]
    Interrupted,

    #[error("成功任务缺少结果")]
    MissingResult,

    #[error("数据库中的状态或任务数据无效：{0}")]
    InvalidState(String),

    #[error("任务状态已变化，当前写入失效")]
    InvalidTransition,

    #[error("故障注入：{0:?}")]
    Crash(CrashPoint),

    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use std::path::Path;
use std::time::Duration;

pub struct Runtime {
    conn: Connection,
    crash_point: Option<CrashPoint>,
}

impl Runtime {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, RuntimeError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_millis(100))?;

        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = FULL;

            CREATE TABLE IF NOT EXISTS jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                idempotency_key TEXT NOT NULL UNIQUE,
                input TEXT NOT NULL,
                state TEXT NOT NULL CHECK (state IN ('pending', 'running', 'succeeded')),
                attempts INTEGER NOT NULL CHECK (attempts >= 0),
                result TEXT,
                CHECK (
                    (state IN ('pending', 'running') AND result IS NULL)
                    OR (state = 'succeeded' AND result IS NOT NULL)
                )
            );
            ",
        )?;

        Ok(Self {
            conn,
            crash_point: None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobState {
    Pending,
    Running,
    Succeeded,
}

impl JobState {
    fn parse(value: String) -> Result<Self, RuntimeError> {
        match value.as_str() {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            _ => Err(RuntimeError::InvalidState(value)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct JobRecord {
    pub id: i64,
    pub key: IdempotencyKey,
    pub input: String,
    pub state: JobState,
    pub attempts: u32,
    pub result: Option<String>,
}

type RawJob = (i64, String, String, String, i64, Option<String>);

fn read_job_row(row: &Row<'_>) -> rusqlite::Result<RawJob> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn decode_job(raw: RawJob) -> Result<JobRecord, RuntimeError> {
    let attempts = u32::try_from(raw.4)
        .map_err(|_| RuntimeError::InvalidState(format!("attempts={}", raw.4)))?;

    Ok(JobRecord {
        id: raw.0,
        key: IdempotencyKey::new(raw.1)?,
        input: raw.2,
        state: JobState::parse(raw.3)?,
        attempts,
        result: raw.5,
    })
}

fn find_job(conn: &Connection, key: &IdempotencyKey) -> Result<Option<JobRecord>, RuntimeError> {
    let raw = conn
        .query_row(
            "SELECT id, idempotency_key, input, state, attempts, result
             FROM jobs WHERE idempotency_key = ?1",
            params![key.as_str()],
            read_job_row,
        )
        .optional()?;

    raw.map(decode_job).transpose()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutionResponse {
    pub job_id: i64,
    pub key: IdempotencyKey,
    pub result: String,
    pub attempts: u32,
    pub replayed: bool,
}

enum ClaimDecision {
    Execute { job_id: i64, attempts: u32 },
    Replay(ExecutionResponse),
}

fn claim(tx: &Transaction, request: &ExecuteRequest) -> Result<ClaimDecision, RuntimeError> {
    if let Some(existing) = find_job(tx, &request.key)? {
        if existing.input != request.input {
            return Err(RuntimeError::KeyConflict);
        }

        match existing.state {
            JobState::Succeeded => {
                let result = existing.result.ok_or(RuntimeError::MissingResult)?;

                return Ok(ClaimDecision::Replay(ExecutionResponse {
                    job_id: existing.id,
                    key: existing.key,
                    result,
                    attempts: existing.attempts,
                    replayed: true,
                }));
            }
            JobState::Running => return Err(RuntimeError::Interrupted),
            JobState::Pending => {
                let attempts = existing.attempts + 1;
                let changed = tx.execute(
                    "UPDATE jobs SET state = 'running', attempts = ?2
                     WHERE id = ?1 AND state = 'pending'",
                    params![existing.id, attempts],
                )?;

                if changed != 1 {
                    return Err(RuntimeError::InvalidTransition);
                }

                return Ok(ClaimDecision::Execute {
                    job_id: existing.id,
                    attempts,
                });
            }
        }
    }

    tx.execute(
        "INSERT INTO jobs (idempotency_key, input, state, attempts, result)
         VALUES (?1, ?2, 'running', 1, NULL)",
        params![request.key.as_str(), request.input.as_str()],
    )?;

    Ok(ClaimDecision::Execute {
        job_id: tx.last_insert_rowid(),
        attempts: 1,
    })
}

fn check_crash(configured: Option<CrashPoint>, current: CrashPoint) -> Result<(), RuntimeError> {
    if configured == Some(current) {
        Err(RuntimeError::Crash(current))
    } else {
        Ok(())
    }
}

impl Runtime {
    pub fn set_crash_point(&mut self, point: CrashPoint) {
        self.crash_point = Some(point);
    }
}

fn perform_work(input: &str) -> String {
    let sum = input.bytes().fold(0_u64, |acc, byte| acc + u64::from(byte));
    format!("byte-sum:{sum}")
}

impl Runtime {
    pub fn execute(&mut self, request: ExecuteRequest) -> Result<ExecutionResponse, RuntimeError> {
        let decision = {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;

            let decision = claim(&tx, &request)?;
            check_crash(self.crash_point, CrashPoint::BeforeClaimCommit)?;
            tx.commit()?;
            check_crash(self.crash_point, CrashPoint::AfterClaimCommit)?;
            decision
        };

        let (job_id, attempts) = match decision {
            ClaimDecision::Replay(response) => return Ok(response),
            ClaimDecision::Execute { job_id, attempts } => (job_id, attempts),
        };

        let result = perform_work(&request.input);

        {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE jobs
                 SET state = 'succeeded', result = ?2
                 WHERE id = ?1 AND state = 'running'",
                params![job_id, &result],
            )?;

            if changed != 1 {
                return Err(RuntimeError::InvalidTransition);
            }

            check_crash(self.crash_point, CrashPoint::BeforeResultCommit)?;
            tx.commit()?;
        }

        check_crash(self.crash_point, CrashPoint::AfterResultCommit)?;

        Ok(ExecutionResponse {
            job_id,
            key: request.key,
            result,
            attempts,
            replayed: false,
        })
    }
}

#[derive(Debug)]
pub struct RecoveryReport {
    pub reset: u64,
    pub executed: Vec<ExecutionResponse>,
}

impl Runtime {
    pub fn recover(&mut self) -> Result<RecoveryReport, RuntimeError> {
        let reset = {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let reset = tx.execute(
                "UPDATE jobs SET state = 'pending' WHERE state = 'running'",
                [],
            )?;
            tx.commit()?;
            reset as u64
        };

        let pending: Vec<ExecuteRequest> = self
            .list_jobs()?
            .into_iter()
            .filter(|job| job.state == JobState::Pending)
            .map(|job| ExecuteRequest {
                key: job.key,
                input: job.input,
            })
            .collect();

        let mut executed = Vec::new();

        for request in pending {
            let response = self.execute(request)?;
            executed.push(response);
        }

        Ok(RecoveryReport { reset, executed })
    }
}

impl Runtime {
    #[allow(dead_code)]
    pub fn status(&self, key: &IdempotencyKey) -> Result<Option<JobRecord>, RuntimeError> {
        find_job(&self.conn, key)
    }

    #[allow(dead_code)]
    pub fn job_count(&self) -> Result<u64, RuntimeError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM jobs", [], |row| row.get(0))?;
        Ok(count as u64)
    }

    pub fn list_jobs(&self) -> Result<Vec<JobRecord>, RuntimeError> {
        let mut statement = self.conn.prepare(
            "SELECT id, idempotency_key, input, state, attempts, result
             FROM jobs ORDER BY id",
        )?;

        let rows = statement.query_map([], read_job_row)?;
        let mut jobs = Vec::new();

        for row in rows {
            jobs.push(decode_job(row?)?);
        }

        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn harness() -> (Runtime, std::path::PathBuf, TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("jobs.db");
        let runtime = Runtime::open(&path).unwrap();
        (runtime, path, directory)
    }

    fn request(key: &str) -> ExecuteRequest {
        ExecuteRequest::new(key, "Rust").unwrap()
    }

    #[test]
    fn duplicate_key_replays_without_new_execution() {
        let (mut runtime, _path, _directory) = harness();

        let first = runtime.execute(request("same-key")).unwrap();
        let second = runtime.execute(request("same-key")).unwrap();

        assert!(!first.replayed);
        assert!(second.replayed);
        assert_eq!(first.result, second.result);
        assert_eq!(second.attempts, 1);
        assert_eq!(runtime.job_count().unwrap(), 1);
    }

    #[test]
    fn same_key_with_different_input_is_rejected() {
        let (mut runtime, _path, _directory) = harness();
        runtime.execute(request("conflict-key")).unwrap();

        let other = ExecuteRequest::new("conflict-key", "Go").unwrap();
        assert!(matches!(
            runtime.execute(other),
            Err(RuntimeError::KeyConflict)
        ));
        assert_eq!(runtime.job_count().unwrap(), 1);
    }

    #[test]
    fn crash_before_claim_commit_rolls_back() {
        let (mut runtime, path, _directory) = harness();
        runtime.set_crash_point(CrashPoint::BeforeClaimCommit);

        assert!(matches!(
            runtime.execute(request("before-claim")),
            Err(RuntimeError::Crash(CrashPoint::BeforeClaimCommit))
        ));

        drop(runtime);
        let reopened = Runtime::open(&path).unwrap();
        assert_eq!(reopened.job_count().unwrap(), 0);
    }

    #[test]
    fn crash_after_claim_commit_is_recovered() {
        let (mut runtime, path, _directory) = harness();
        runtime.set_crash_point(CrashPoint::AfterClaimCommit);

        assert!(runtime.execute(request("after-claim")).is_err());
        drop(runtime);

        let mut reopened = Runtime::open(&path).unwrap();
        let before = reopened
            .status(&IdempotencyKey::new("after-claim").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(before.state, JobState::Running);
        assert_eq!(before.attempts, 1);

        let report = reopened.recover().unwrap();
        assert_eq!(report.reset, 1);
        assert_eq!(report.executed.len(), 1);

        let after = reopened
            .status(&IdempotencyKey::new("after-claim").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(after.state, JobState::Succeeded);
        assert_eq!(after.attempts, 2);
        assert_eq!(after.result.as_deref(), Some("byte-sum:430"));
    }

    #[test]
    fn crash_before_result_commit_recovers_from_running() {
        let (mut runtime, path, _directory) = harness();
        runtime.set_crash_point(CrashPoint::BeforeResultCommit);

        assert!(runtime.execute(request("before-result")).is_err());
        drop(runtime);

        let mut reopened = Runtime::open(&path).unwrap();
        let report = reopened.recover().unwrap();

        assert_eq!(report.reset, 1);
        assert_eq!(report.executed.len(), 1);
        assert_eq!(report.executed[0].attempts, 2);
        assert!(!report.executed[0].replayed);
    }

    #[test]
    fn crash_after_result_commit_replays_saved_response() {
        let (mut runtime, path, _directory) = harness();
        runtime.set_crash_point(CrashPoint::AfterResultCommit);

        assert!(runtime.execute(request("after-result")).is_err());
        drop(runtime);

        let mut reopened = Runtime::open(&path).unwrap();
        let report = reopened.recover().unwrap();
        assert_eq!(report.reset, 0);
        assert_eq!(report.executed.len(), 0);

        let response = reopened.execute(request("after-result")).unwrap();
        assert!(response.replayed);
        assert_eq!(response.attempts, 1);
        assert_eq!(response.result, "byte-sum:430");
        assert_eq!(reopened.job_count().unwrap(), 1);
    }
}
