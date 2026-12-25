use crate::audit::{AuditError, AuditLog};
use crate::graph::{GraphError, TaskSpec, topological_order};
use crate::model::{
    CompletionRequest, ModelAction, ModelProvider, OutputError, ProviderError, parse_action,
};
use crate::search::{SearchEngine, SearchHit, VectorError};
use crate::store::{Store, StoreError, TaskRecord, TaskState};
use serde::Serialize;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

#[derive(Clone, Copy)]
pub enum FailPoint {
    AfterClaim,
}

#[derive(Debug, Error)]
pub enum TaskError {
    #[error(transparent)]
    Search(#[from] VectorError),

    #[error(transparent)]
    Provider(#[from] ProviderError),

    #[error(transparent)]
    Output(#[from] OutputError),

    #[error("执行并发许可已关闭")]
    Semaphore,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Audit(#[from] AuditError),

    #[error(transparent)]
    Graph(#[from] GraphError),

    #[error(transparent)]
    Search(#[from] VectorError),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error("任务 {task_id} 执行失败：{message}")]
    TaskFailed { task_id: String, message: String },

    #[error("没有可执行任务，可能依赖失败或被阻塞：{0:?}")]
    Blocked(Vec<String>),

    #[error("模拟崩溃：任务认领后")]
    CrashSimulated,

    #[error("worker join 失败：{0}")]
    Join(#[from] tokio::task::JoinError),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error("max_concurrency 必须大于 0")]
    InvalidConcurrency,
}

#[derive(Debug, Serialize)]
pub struct TaskResult {
    pub task_id: String,
    pub context: Vec<SearchHit>,
    pub action: ModelAction,
    pub tool_results: Vec<SearchHit>,
}

async fn execute_task(
    record: TaskRecord,
    search: Arc<SearchEngine>,
    provider: Arc<dyn ModelProvider>,
    semaphore: Arc<Semaphore>,
) -> Result<TaskResult, TaskError> {
    let _permit = semaphore
        .acquire_owned()
        .await
        .map_err(|_| TaskError::Semaphore)?;
    let context = search.search(&record.spec.query, 2, None)?;
    let context_ids: Vec<&str> = context.iter().map(|hit| hit.document.id.as_str()).collect();
    let prompt = format!(
        "任务查询：{}\n已检索上下文：{:?}\n只返回协议 JSON。",
        record.spec.query, context_ids
    );

    let raw = provider.complete(CompletionRequest { prompt }).await?;
    let action = parse_action(&raw)?;
    let tool_results = match &action {
        ModelAction::Respond { .. } => Vec::new(),
        ModelAction::CallTool { name, arguments } if name == "search" => {
            search.search(&arguments.query, arguments.limit, None)?
        }
        ModelAction::CallTool { .. } => unreachable!("parse_action 已拒绝未知工具"),
    };

    Ok(TaskResult {
        task_id: record.spec.id,
        context,
        action,
        tool_results,
    })
}

pub struct Runtime {
    store: Store,
    audit: AuditLog,
    search: Arc<SearchEngine>,
    provider: Arc<dyn ModelProvider>,
    semaphore: Arc<Semaphore>,
    fail_point: Option<FailPoint>,
}

impl Runtime {
    pub fn open(
        directory: &Path,
        provider: Arc<dyn ModelProvider>,
        max_concurrency: usize,
        fail_point: Option<FailPoint>,
    ) -> Result<Self, RuntimeError> {
        if max_concurrency == 0 {
            return Err(RuntimeError::InvalidConcurrency);
        }

        std::fs::create_dir_all(directory)?;
        let search = SearchEngine::from_texts(
            64,
            &[
                (
                    "rust-async",
                    "rust async tasks use tokio spawn and await for concurrent execution",
                ),
                (
                    "rust-ownership",
                    "rust ownership borrowing and moves prevent accidental data sharing between threads",
                ),
                (
                    "sqlite-recovery",
                    "sqlite recovery transactions restore pending work after process crashes and restarts",
                ),
                (
                    "audit-chain",
                    "sha hashes connect ordered audit events and reveal unexpected log changes",
                ),
            ],
        )?;

        Ok(Self {
            store: Store::open(&directory.join("runtime.db"))?,
            audit: AuditLog::open(directory.join("audit.jsonl"))?,
            search: Arc::new(search),
            provider,
            semaphore: Arc::new(Semaphore::new(max_concurrency)),
            fail_point,
        })
    }

    pub fn submit(&mut self, spec: TaskSpec) -> Result<(), RuntimeError> {
        self.store.submit(&spec)?;
        self.audit
            .append("task_submitted", json!({"task_id": spec.id}))?;
        Ok(())
    }

    pub fn records(&self) -> Result<Vec<TaskRecord>, RuntimeError> {
        Ok(self.store.list()?)
    }

    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    pub async fn run_all(&mut self) -> Result<Vec<TaskResult>, RuntimeError> {
        let recovered = self.store.recover_running()?;
        if recovered > 0 {
            self.audit
                .append("tasks_recovered", json!({"count": recovered}))?;
        }

        let initial = self.store.list()?;
        let specs: Vec<TaskSpec> = initial.iter().map(|record| record.spec.clone()).collect();
        topological_order(&specs)?;
        let mut results = Vec::new();

        loop {
            let records = self.store.list()?;
            if records
                .iter()
                .all(|record| matches!(record.state, TaskState::Succeeded | TaskState::Failed))
            {
                break;
            }

            let ready: Vec<TaskRecord> = records
                .iter()
                .filter(|record| {
                    record.state == TaskState::Pending
                        && record.spec.dependencies.iter().all(|dependency| {
                            records.iter().any(|candidate| {
                                candidate.spec.id == *dependency
                                    && candidate.state == TaskState::Succeeded
                            })
                        })
                })
                .cloned()
                .collect();

            if ready.is_empty() {
                let blocked = records
                    .into_iter()
                    .filter(|record| record.state == TaskState::Pending)
                    .map(|record| record.spec.id)
                    .collect();
                return Err(RuntimeError::Blocked(blocked));
            }

            let mut claimed = Vec::new();
            for record in ready {
                if self.store.claim(&record.spec.id)? {
                    self.audit
                        .append("task_started", json!({"task_id": &record.spec.id}))?;
                    claimed.push(record);
                }
            }

            if matches!(self.fail_point, Some(FailPoint::AfterClaim)) {
                return Err(RuntimeError::CrashSimulated);
            }

            let mut workers = JoinSet::new();
            for record in claimed {
                let search = self.search.clone();
                let provider = self.provider.clone();
                let semaphore = self.semaphore.clone();
                workers.spawn(async move {
                    let task_id = record.spec.id.clone();
                    let result = execute_task(record, search, provider, semaphore).await;
                    (task_id, result)
                });
            }

            let mut completed = Vec::new();
            while let Some(joined) = workers.join_next().await {
                completed.push(joined?);
            }
            completed.sort_by(|left, right| left.0.cmp(&right.0)); // 并发完成顺序不影响落库与审计顺序。

            let mut first_failure = None;
            for (task_id, outcome) in completed {
                match outcome {
                    Ok(result) => {
                        let result_json = serde_json::to_string(&result)?;
                        let result_value = serde_json::to_value(&result)?;
                        self.store.complete(&task_id, &result_json)?;
                        self.audit.append(
                            "task_completed",
                            json!({"task_id": task_id, "result": result_value}),
                        )?;
                        results.push(result);
                    }
                    Err(error) => {
                        let message = error.to_string();
                        self.store.fail(&task_id, &message)?;
                        self.audit.append(
                            "task_failed",
                            json!({"task_id": &task_id, "error": &message}),
                        )?;
                        if first_failure.is_none() {
                            first_failure = Some((task_id, message));
                        }
                    }
                }
            }

            if let Some((task_id, message)) = first_failure {
                return Err(RuntimeError::TaskFailed { task_id, message });
            }
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MockProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DelayProbe {
        active: AtomicUsize,
        maximum: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ModelProvider for DelayProbe {
        async fn complete(&self, _request: CompletionRequest) -> Result<String, ProviderError> {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.maximum.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            Ok(r#"{"action":"respond","message":"ok"}"#.to_owned())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn independent_tasks_obey_concurrency_limit() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(DelayProbe {
            active: AtomicUsize::new(0),
            maximum: AtomicUsize::new(0),
        });
        let mut runtime = Runtime::open(directory.path(), provider.clone(), 2, None).unwrap();

        for index in 0..4 {
            runtime
                .submit(TaskSpec {
                    id: format!("task-{index}"),
                    query: "rust async".to_owned(),
                    dependencies: vec![],
                })
                .unwrap();
        }

        let results = runtime.run_all().await.unwrap();
        assert_eq!(results.len(), 4);
        assert_eq!(provider.maximum.load(Ordering::SeqCst), 2);
        assert_eq!(runtime.audit.len(), 12);
        runtime.audit.verify().unwrap();
    }

    #[tokio::test]
    async fn crash_reopens_and_finishes_without_duplicate_success() {
        let directory = tempfile::tempdir().unwrap();
        let provider = Arc::new(MockProvider);
        let mut runtime = Runtime::open(
            directory.path(),
            provider.clone(),
            2,
            Some(FailPoint::AfterClaim),
        )
        .unwrap();

        runtime
            .submit(TaskSpec {
                id: "a".to_owned(),
                query: "rust async".to_owned(),
                dependencies: vec![],
            })
            .unwrap();
        runtime
            .submit(TaskSpec {
                id: "b".to_owned(),
                query: "sqlite recovery".to_owned(),
                dependencies: vec!["a".to_owned()],
            })
            .unwrap();

        assert!(matches!(
            runtime.run_all().await,
            Err(RuntimeError::CrashSimulated)
        ));
        drop(runtime);

        let mut runtime = Runtime::open(directory.path(), provider, 2, None).unwrap();
        assert_eq!(runtime.run_all().await.unwrap().len(), 2);
        assert_eq!(runtime.run_all().await.unwrap().len(), 0);
        assert_eq!(runtime.audit.len(), 8);
        runtime.audit.verify().unwrap();
    }
}
