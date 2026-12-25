use crate::model::{Task, TaskKind, TaskState, is_terminal};
use crate::store::{MemoryTaskStore, StoreError, TaskPage, TaskStore};
use axum::Json;
use axum::Router;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Mutex, Semaphore, broadcast};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

#[derive(Clone, Debug, Serialize)]
pub struct ExecutionRecord {
    pub message: String,
    pub elapsed_ms: u128,
}

#[derive(Clone, Debug, Serialize)]
struct TaskEvent {
    task_id: String,
    state: TaskState,
    message: Option<String>,
}

struct AppInner {
    store: MemoryTaskStore,
    executions: HashMap<String, ExecutionRecord>,
    cancellations: HashMap<String, CancellationToken>,
}

#[derive(Clone)]
struct AppState {
    inner: Arc<Mutex<AppInner>>,
    semaphore: Arc<Semaphore>,
    task_timeout: Duration,
    shutdown: CancellationToken,
    tracker: TaskTracker,
    events: broadcast::Sender<TaskEvent>,
}

#[derive(Clone)]
pub struct AppControl {
    shutdown: CancellationToken,
    tracker: TaskTracker,
}

impl AppControl {
    pub fn begin_shutdown(&self) {
        self.shutdown.cancel();
        self.tracker.close();
    }

    pub async fn wait_for_tasks(&self) {
        self.tracker.wait().await;
    }
}

#[derive(Debug, Error)]
enum ExecutionError {
    #[error("Wait 参数必须是毫秒整数，实际为 {0}")]
    InvalidWaitInput(String),

    #[error("任务按定义执行失败")]
    SimulatedFailure,

    #[error("任务执行超过 {0} ms")]
    Timeout(u128),
}

async fn execute_task(task: &Task) -> Result<String, ExecutionError> {
    match task.kind {
        TaskKind::Echo => Ok(task.input.clone()),
        TaskKind::Wait => {
            let millis = task
                .input
                .parse::<u64>()
                .map_err(|_| ExecutionError::InvalidWaitInput(task.input.clone()))?;

            tokio::time::sleep(Duration::from_millis(millis)).await;
            Ok(format!("waited {millis} ms"))
        }
        TaskKind::Fail => Err(ExecutionError::SimulatedFailure),
    }
}

fn terminal_result(
    outcome: Result<String, ExecutionError>,
    started: std::time::Instant,
) -> (TaskState, ExecutionRecord) {
    let elapsed_ms = started.elapsed().as_millis();

    match outcome {
        Ok(message) => (
            TaskState::Succeeded,
            ExecutionRecord {
                message,
                elapsed_ms,
            },
        ),
        Err(error) => (
            TaskState::Failed,
            ExecutionRecord {
                message: error.to_string(),
                elapsed_ms,
            },
        ),
    }
}

#[derive(Debug)]
enum ApiError {
    BadRequest { code: &'static str, message: String },
    NotFound(String),
    Conflict { code: &'static str, message: String },
    Internal(String),
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::BadRequest { code, message } => (StatusCode::BAD_REQUEST, code, message),
            Self::NotFound(message) => (StatusCode::NOT_FOUND, "TASK_NOT_FOUND", message),
            Self::Conflict { code, message } => (StatusCode::CONFLICT, code, message),
            Self::Internal(message) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", message),
        };

        (status, Json(ErrorBody { code, message })).into_response()
    }
}

fn map_store_error(error: StoreError) -> ApiError {
    match error {
        StoreError::AlreadyExists(id) => ApiError::Conflict {
            code: "TASK_EXISTS",
            message: format!("任务 {id} 已存在"),
        },
        StoreError::NotFound(id) => ApiError::NotFound(format!("任务 {id} 不存在")),
        StoreError::InvalidLimit => ApiError::BadRequest {
            code: "INVALID_LIMIT",
            message: "limit 必须在 1..=100 之间".to_string(),
        },
        StoreError::InvalidTask { message, .. } => ApiError::BadRequest {
            code: "INVALID_TASK",
            message,
        },
        other => {
            eprintln!("存储内部错误：{other}");
            ApiError::Internal("任务存储失败".to_string())
        }
    }
}

fn publish(state: &AppState, task_id: &str, task_state: TaskState, message: Option<String>) {
    let event = TaskEvent {
        task_id: task_id.to_string(),
        state: task_state,
        message,
    };

    // 没有订阅者不是业务错误；事件不是持久化日志。
    let _ = state.events.send(event);
}

async fn mark_running(state: &AppState, id: &str) -> Result<(), ApiError> {
    let mut inner = state.inner.lock().await;

    let mut task = inner
        .store
        .get(id)
        .map_err(map_store_error)?
        .cloned()
        .ok_or_else(|| ApiError::NotFound(id.to_string()))?;

    task.history.push(TaskState::Running);
    inner.store.update(task).map_err(map_store_error)?;

    let task_id = id.to_string();
    drop(inner);

    publish(state, &task_id, TaskState::Running, None);
    Ok(())
}

async fn finish_task(
    state: &AppState,
    id: &str,
    terminal: TaskState,
    record: ExecutionRecord,
) -> Result<(), ApiError> {
    let mut inner = state.inner.lock().await;

    let mut task = inner
        .store
        .get(id)
        .map_err(map_store_error)?
        .cloned()
        .ok_or_else(|| ApiError::NotFound(id.to_string()))?;

    task.history.push(terminal);
    inner.store.update(task).map_err(map_store_error)?;

    let previous = inner.executions.insert(id.to_string(), record.clone());
    debug_assert!(previous.is_none(), "同一任务不应重复写入执行记录");

    let message = record.message;
    let task_id = id.to_string();
    drop(inner);

    publish(state, &task_id, terminal, Some(message));
    Ok(())
}

async fn finish_cancelled(
    state: &AppState,
    id: &str,
    message: &str,
    elapsed_ms: u128,
) -> Result<(), ApiError> {
    let record = ExecutionRecord {
        message: message.to_string(),
        elapsed_ms,
    };

    finish_task(state, id, TaskState::Cancelled, record).await
}

async fn run_task_inner(
    state: &AppState,
    task: Task,
    cancel: CancellationToken,
) -> Result<(), ApiError> {
    let _permit = tokio::select! {
        biased;

        _ = cancel.cancelled() => {
            finish_cancelled(state, &task.id, "用户取消", 0).await?;
            return Ok(());
        }
        _ = state.shutdown.cancelled() => {
            finish_cancelled(state, &task.id, "服务停机", 0).await?;
            return Ok(());
        }
        permit = state.semaphore.acquire() => {
            permit.map_err(|_| ApiError::Internal("执行信号量已关闭".to_string()))?
        }
    };

    mark_running(state, &task.id).await?;

    let started = std::time::Instant::now();
    let execution = tokio::time::timeout(state.task_timeout, execute_task(&task));
    tokio::pin!(execution);

    let outcome = tokio::select! {
        biased;

        _ = cancel.cancelled() => {
            finish_cancelled(
                state,
                &task.id,
                "用户取消",
                started.elapsed().as_millis()
            ).await?;
            return Ok(());
        }
        _ = state.shutdown.cancelled() => {
            finish_cancelled(
                state,
                &task.id,
                "服务停机",
                started.elapsed().as_millis()
            ).await?;
            return Ok(());
        }
        result = &mut execution => {
            match result {
                Ok(outcome) => outcome,
                Err(_) => Err(ExecutionError::Timeout(
                    state.task_timeout.as_millis()
                )),
            }
        }
    };

    let (terminal, record) = terminal_result(outcome, started);
    finish_task(state, &task.id, terminal, record).await
}

async fn run_task(state: AppState, task: Task, cancel: CancellationToken) {
    let task_id = task.id.clone();

    if let Err(error) = run_task_inner(&state, task, cancel).await {
        eprintln!("后台任务 {task_id} 收尾失败：{error:?}");
    }

    let mut inner = state.inner.lock().await;
    let removed = inner.cancellations.remove(&task_id);
    debug_assert!(removed.is_some(), "结束任务必须清理取消令牌");
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTaskRequest {
    id: String,
    kind: TaskKind,
    input: String,
}

#[derive(Serialize)]
struct TaskResponse {
    task: Task,
    execution: Option<ExecutionRecord>,
}

async fn create_task(
    State(state): State<AppState>,
    payload: Result<Json<CreateTaskRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<TaskResponse>), ApiError> {
    let Json(request) = payload.map_err(|rejection| ApiError::BadRequest {
        code: "INVALID_JSON",
        message: rejection.body_text(),
    })?;

    let task = Task {
        id: request.id,
        kind: request.kind,
        dependencies: Vec::new(),
        input: request.input,
        history: vec![TaskState::Pending],
    };

    let cancel = CancellationToken::new();

    {
        let mut inner = state.inner.lock().await;
        inner.store.insert(task.clone()).map_err(map_store_error)?;

        let previous = inner.cancellations.insert(task.id.clone(), cancel.clone());
        debug_assert!(previous.is_none(), "新任务不应已有取消令牌");
    }

    let response = TaskResponse {
        task: task.clone(),
        execution: None,
    };

    publish(&state, &task.id, TaskState::Pending, None);

    let background_state = state.clone();
    let background_task = task.clone();

    state.tracker.spawn(async move {
        run_task(background_state, background_task, cancel).await;
    });

    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn get_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<TaskResponse>, ApiError> {
    let inner = state.inner.lock().await;

    let task = inner
        .store
        .get(&id)
        .map_err(map_store_error)?
        .cloned()
        .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;

    let execution = inner.executions.get(&id).cloned();

    Ok(Json(TaskResponse { task, execution }))
}

#[derive(Deserialize)]
struct ListQuery {
    cursor: Option<String>,
    limit: Option<usize>,
}

async fn list_tasks(
    State(state): State<AppState>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<TaskPage>, ApiError> {
    let Query(query) = query.map_err(|rejection| ApiError::BadRequest {
        code: "INVALID_QUERY",
        message: rejection.body_text(),
    })?;

    let limit = query.limit.unwrap_or(20);
    let inner = state.inner.lock().await;

    let page = inner
        .store
        .list(query.cursor.as_deref(), limit)
        .map_err(map_store_error)?;

    Ok(Json(page))
}

async fn cancel_task(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let (cancel, current_state) = {
        let inner = state.inner.lock().await;

        let task = inner
            .store
            .get(&id)
            .map_err(map_store_error)?
            .cloned()
            .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;

        let current_state = task.history.last().copied().unwrap_or(TaskState::Pending);
        let cancel = inner.cancellations.get(&id).cloned();

        (cancel, current_state)
    };

    if is_terminal(current_state) {
        return Err(ApiError::Conflict {
            code: "TASK_NOT_RUNNING",
            message: format!("任务 {id} 已经结束"),
        });
    }

    let cancel = cancel.ok_or_else(|| ApiError::Conflict {
        code: "TASK_NOT_RUNNING",
        message: format!("任务 {id} 正在结束"),
    })?;

    cancel.cancel();

    Ok(StatusCode::ACCEPTED)
}

async fn subscribe_events(
    State(state): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let mut receiver = state.events.subscribe();
    let shutdown = state.shutdown.clone();

    let stream = async_stream::stream! {
        loop {
            let event = tokio::select! {
                _ = shutdown.cancelled() => break,
                message = receiver.recv() => match message {
                    Ok(event) => {
                        let data = serde_json::to_string(&event)
                            .expect("TaskEvent 只包含可序列化字段");

                        Event::default().event("task").data(data)
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        Event::default()
                            .event("warning")
                            .data(format!("skipped={skipped}"))
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            };

            yield Ok::<_, Infallible>(event);
        }
    };

    Sse::new(stream).keep_alive(KeepAlive::default())
}

pub fn router(concurrency: usize, timeout_ms: u64) -> (Router, AppControl) {
    assert!(concurrency > 0, "后台并发数必须大于 0");
    assert!(timeout_ms > 0, "任务超时必须大于 0");

    let shutdown = CancellationToken::new();
    let tracker = TaskTracker::new();
    let (events, _) = broadcast::channel(64);

    let state = AppState {
        inner: Arc::new(Mutex::new(AppInner {
            store: MemoryTaskStore::default(),
            executions: HashMap::new(),
            cancellations: HashMap::new(),
        })),
        semaphore: Arc::new(Semaphore::new(concurrency)),
        task_timeout: Duration::from_millis(timeout_ms),
        shutdown: shutdown.clone(),
        tracker: tracker.clone(),
        events,
    };

    let control = AppControl { shutdown, tracker };
    let app = Router::new()
        .route("/tasks", post(create_task).get(list_tasks))
        .route("/tasks/{id}", get(get_task))
        .route("/tasks/{id}/cancel", post(cancel_task))
        .route("/events", get(subscribe_events))
        .with_state(state);

    (app, control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn body_bytes(response: Response) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec()
    }

    async fn wait_terminal(app: &Router, id: &str) -> serde_json::Value {
        for _ in 0..200 {
            let request = Request::builder()
                .uri(format!("/tasks/{id}"))
                .body(Body::empty())
                .unwrap();

            let response = app.clone().oneshot(request).await.unwrap();
            let bytes = body_bytes(response).await;
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let history = value["task"]["history"].as_array().unwrap();

            if history.last().is_some_and(|state| {
                matches!(state.as_str(), Some("succeeded" | "failed" | "cancelled"))
            }) {
                return value;
            }

            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        panic!("任务 {id} 未进入终态");
    }

    #[tokio::test]
    async fn create_duplicate_and_get_task() {
        let (app, _control) = router(2, 100);

        let request = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"echo-a","kind":"echo","input":"hello"}"#,
            ))
            .unwrap();

        let created = app.clone().oneshot(request).await.unwrap();
        assert_eq!(created.status(), StatusCode::ACCEPTED);

        let duplicate = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"echo-a","kind":"echo","input":"hello"}"#,
            ))
            .unwrap();

        let conflict = app.clone().oneshot(duplicate).await.unwrap();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);

        let bytes = body_bytes(conflict).await;
        let error: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(error["code"], "TASK_EXISTS");

        // Echo 很快，但后台任务与请求仍是并发的；最多轮询 100 次。
        for _ in 0..100 {
            let get = Request::builder()
                .uri("/tasks/echo-a")
                .body(Body::empty())
                .unwrap();

            let response = app.clone().oneshot(get).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = body_bytes(response).await;
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

            if value["task"]["history"] == serde_json::json!(["pending", "running", "succeeded"]) {
                assert_eq!(value["execution"]["message"], "hello");
                return;
            }

            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        panic!("后台任务未在预期轮询内进入成功终态");
    }

    #[tokio::test]
    async fn invalid_requests_have_structured_errors() {
        let (app, _control) = router(1, 100);

        let invalid_limit = Request::builder()
            .uri("/tasks?limit=0")
            .body(Body::empty())
            .unwrap();

        let response = app.clone().oneshot(invalid_limit).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = body_bytes(response).await;
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], "INVALID_LIMIT");

        let invalid_query = Request::builder()
            .uri("/tasks?limit=abc")
            .body(Body::empty())
            .unwrap();

        let response = app.clone().oneshot(invalid_query).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = body_bytes(response).await;
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], "INVALID_QUERY");

        let invalid_wait = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"wait-bad","kind":"wait","input":"abc"}"#,
            ))
            .unwrap();

        let response = app.clone().oneshot(invalid_wait).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = body_bytes(response).await;
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], "INVALID_TASK");

        let missing = Request::builder()
            .uri("/tasks/missing")
            .body(Body::empty())
            .unwrap();

        let response = app.oneshot(missing).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let bytes = body_bytes(response).await;
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], "TASK_NOT_FOUND");
    }

    #[tokio::test]
    async fn failed_task_keeps_service_available() {
        let (app, _control) = router(1, 100);

        let create = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"fail-a","kind":"fail","input":"expected"}"#,
            ))
            .unwrap();

        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);

        let list = Request::builder()
            .uri("/tasks")
            .body(Body::empty())
            .unwrap();

        let response = app.oneshot(list).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn wait_task_times_out() {
        let (app, _control) = router(1, 10);

        let create = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"wait-timeout","kind":"wait","input":"1000"}"#,
            ))
            .unwrap();

        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);

        let value = wait_terminal(&app, "wait-timeout").await;
        assert_eq!(
            value["task"]["history"],
            serde_json::json!(["pending", "running", "failed"])
        );
        assert!(
            value["execution"]["message"]
                .as_str()
                .unwrap()
                .contains("超过 10 ms")
        );
    }

    #[tokio::test]
    async fn running_task_can_be_cancelled() {
        let (app, _control) = router(1, 5_000);

        let create = Request::builder()
            .method("POST")
            .uri("/tasks")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"id":"wait-cancel","kind":"wait","input":"1000"}"#,
            ))
            .unwrap();

        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);

        let cancel = Request::builder()
            .method("POST")
            .uri("/tasks/wait-cancel/cancel")
            .body(Body::empty())
            .unwrap();

        let response = app.clone().oneshot(cancel).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);

        let value = wait_terminal(&app, "wait-cancel").await;
        let history = &value["task"]["history"];

        assert!(
            *history == serde_json::json!(["pending", "cancelled"])
                || *history == serde_json::json!(["pending", "running", "cancelled"])
        );
    }

    #[tokio::test]
    async fn task_publishes_terminal_event_and_cleans_up() {
        let shutdown = CancellationToken::new();
        let tracker = TaskTracker::new();
        let (events, _) = broadcast::channel(8);

        let state = AppState {
            inner: Arc::new(Mutex::new(AppInner {
                store: MemoryTaskStore::default(),
                executions: HashMap::new(),
                cancellations: HashMap::new(),
            })),
            semaphore: Arc::new(Semaphore::new(1)),
            task_timeout: Duration::from_millis(100),
            shutdown,
            tracker: tracker.clone(),
            events,
        };

        let task = Task {
            id: "echo-event".to_string(),
            kind: TaskKind::Echo,
            dependencies: Vec::new(),
            input: "hello".to_string(),
            history: vec![TaskState::Pending],
        };

        state.inner.lock().await.store.insert(task.clone()).unwrap();
        let cancel = CancellationToken::new();
        let previous = state
            .inner
            .lock()
            .await
            .cancellations
            .insert(task.id.clone(), cancel.clone());
        debug_assert!(previous.is_none());

        let mut events = state.events.subscribe();
        run_task(state.clone(), task, cancel).await;

        let terminal_event = loop {
            let event = events.recv().await.unwrap();
            if is_terminal(event.state) {
                break event;
            }
        };

        assert_eq!(terminal_event.state, TaskState::Succeeded);
        assert!(state.inner.lock().await.cancellations.is_empty());
    }

    #[tokio::test]
    async fn sse_closes_when_shutdown_begins() {
        let (app, control) = router(1, 100);

        let events = Request::builder()
            .uri("/events")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(events).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let collect = tokio::spawn(async move { body_bytes(response).await });
        tokio::time::sleep(Duration::from_millis(20)).await;

        control.begin_shutdown();
        let body = tokio::time::timeout(Duration::from_secs(1), collect)
            .await
            .expect("SSE 应在停机后结束")
            .unwrap();

        assert!(!String::from_utf8_lossy(&body).contains("event: task"));
    }
}
