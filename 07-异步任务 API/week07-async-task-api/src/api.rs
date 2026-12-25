use crate::model::{Task, TaskKind, TaskState};
use crate::store::{MemoryTaskStore, StoreError, TaskPage, TaskStore};
use axum::Json;
use axum::Router;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Mutex, Semaphore};

#[derive(Clone, Debug, Serialize)]
pub struct ExecutionRecord {
    pub message: String,
    pub elapsed_ms: u128,
}

struct AppInner {
    store: MemoryTaskStore,
    executions: HashMap<String, ExecutionRecord>,
}

#[derive(Clone)]
struct AppState {
    inner: Arc<Mutex<AppInner>>,
    semaphore: Arc<Semaphore>,
}

impl AppState {
    fn new(concurrency: usize) -> Self {
        assert!(concurrency > 0, "后台并发数必须大于 0");

        Self {
            inner: Arc::new(Mutex::new(AppInner {
                store: MemoryTaskStore::default(),
                executions: HashMap::new(),
            })),
            semaphore: Arc::new(Semaphore::new(concurrency)),
        }
    }
}

#[derive(Debug, Error)]
enum ExecutionError {
    #[error("Wait 参数必须是毫秒整数，实际为 {0}")]
    InvalidWaitInput(String),

    #[error("任务按定义执行失败")]
    SimulatedFailure,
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
    Conflict(String),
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
            Self::Conflict(message) => (StatusCode::CONFLICT, "TASK_EXISTS", message),
            Self::Internal(message) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", message),
        };

        (status, Json(ErrorBody { code, message })).into_response()
    }
}

fn map_store_error(error: StoreError) -> ApiError {
    match error {
        StoreError::AlreadyExists(id) => ApiError::Conflict(format!("任务 {id} 已存在")),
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

    let previous = inner.executions.insert(id.to_string(), record);
    debug_assert!(previous.is_none(), "同一任务不应重复写入执行记录");

    Ok(())
}

async fn run_task(state: AppState, task: Task) {
    let _permit = match state.semaphore.acquire().await {
        Ok(permit) => permit,
        Err(_) => {
            eprintln!("任务 {} 无法取得执行许可", task.id);
            return;
        }
    };

    if let Err(error) = mark_running(&state, &task.id).await {
        eprintln!("任务 {} 无法进入 Running：{error:?}", task.id);
        return;
    }

    let started = std::time::Instant::now();
    let outcome = execute_task(&task).await;
    let (terminal, record) = terminal_result(outcome, started);

    if let Err(error) = finish_task(&state, &task.id, terminal, record).await {
        eprintln!("任务 {} 无法写入终态：{error:?}", task.id);
    }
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

    {
        let mut inner = state.inner.lock().await;
        inner.store.insert(task.clone()).map_err(map_store_error)?;
    }

    let response = TaskResponse {
        task: task.clone(),
        execution: None,
    };

    let background_state = state.clone();
    tokio::spawn(async move {
        run_task(background_state, task).await;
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

pub fn router(concurrency: usize) -> Router {
    let state = AppState::new(concurrency);

    Router::new()
        .route("/tasks", post(create_task).get(list_tasks))
        .route("/tasks/{id}", get(get_task))
        .with_state(state)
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

    #[tokio::test]
    async fn create_duplicate_and_get_task() {
        let app = router(2);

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
        let app = router(1);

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
        let app = router(1);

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
}
