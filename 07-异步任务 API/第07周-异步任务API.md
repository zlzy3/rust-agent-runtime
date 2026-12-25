# 第 07 周：异步任务 API

> 本周目标：使用 Tokio 和 Axum 把任务执行器变成 HTTP 服务，提供创建、查询和分页列出任务接口；后台异步执行 Echo、Wait、Fail，使用信号量限制并发，并返回统一结构的错误响应。

## 1. 本周要交付什么

项目名：`week07-async-task-api`

启动方式：

```bash
# 后台最多同时执行 2 个任务
cargo run -- 2
```

服务地址：

```text
http://127.0.0.1:3000
```

最终接口：

| 方法 | 路径 | 功能 |
|---|---|---|
| POST | `/tasks` | 创建任务并返回 202，随后后台执行 |
| GET | `/tasks/{id}` | 查询任务、状态历史和执行结果 |
| GET | `/tasks?cursor=...&limit=...` | 按 ID 游标分页列出任务 |

最终能力：

- 使用 Tokio 多线程运行时和 Axum 路由；
- 创建任务后立即返回，不让 HTTP 请求等待任务执行完成；
- 使用 `Semaphore` 限制后台执行并发；
- 使用 `tokio::time::sleep` 模拟异步等待，不阻塞工作线程；
- 保证状态按 `Pending → Running → Succeeded/Failed` 转换；
- 使用 `Arc` 共享服务状态，使用 Tokio Mutex 保护内存仓库；
- 不在 `.await` 期间持有仓库锁；
- 对重复 ID、未知 ID、非法分页和 JSON 输入返回结构化错误；
- 使用 Tower 在不启动真实端口的情况下测试 API。

**本周学习主线：HTTP 接口 → 共享状态 → 异步后台任务 → 信号量 → 锁边界 → 状态持久化到内存仓库。**

---

## 2. 先理解：异步、多线程和后台执行不是一回事

### async 不等于自动并行

`async fn` 表示函数可以异步等待。若不调用它、不 `.await` 它，也不交给 `tokio::spawn`，函数体不会自动运行。

本周有三种不同动作：

- `.await`：等待一个异步操作完成，同时允许运行时调度其他任务；
- `tokio::spawn`：把异步任务交给运行时独立执行；
- Tokio 多线程运行时：在多个系统线程上调度可运行的异步任务。

`tokio::time::sleep(...).await` 等待时不会占用一个系统线程睡觉。第五周的 `std::thread::sleep` 则会阻塞当前工作线程。

### 为什么创建任务返回 202 Accepted

POST 请求成功保存任务时，任务只是被接受，尚未执行完成。因此返回：

```text
202 Accepted + Pending
```

调用方随后通过 GET 查询 Running 或最终状态。如果 POST 一直等待执行结束，长任务会长期占用 HTTP 请求，也失去后台任务 API 的意义。

### 本周系统边界

- 使用内存仓库，重启后任务消失；
- 所有任务都是独立任务，不在本服务中执行依赖调度；
- 支持并发限制，但暂不支持主动取消、超时和 SSE 推送；
- Fail 是任务级失败，不会让 HTTP 服务退出；非法 Wait 输入会在创建任务时被 `Task::validate` 拒绝（400 `INVALID_TASK`），不会进入后台执行。

---

## 3. 本周练习规则

- 先解释知识点，再展示代码，最后进行同构填空；
- 每个 `____` 所需名称、规则或 API 都在附近出现；
- 不把大段完整文件直接堆在一起；
- 不用 `std::thread::sleep` 代替 Tokio 异步等待；
- 不持有仓库 MutexGuard 跨越 `.await`；
- 不用无意义 `clone()` 绕过生命周期；
- 测试输入、请求体和预期状态码均由教程提供；
- 不需要外部模型、网络 API 或付费服务。

---

## 4. 复制第六周项目并调整依赖

确认第六周项目已通过验收，然后复制：

```powershell
Copy-Item -Recurse week06-retry-scheduler week07-async-task-api
cd week07-async-task-api
```

修改包名：

```toml
[package]
name = "week07-async-task-api"
version = "0.1.0"
edition = "2024"
```

保留 serde、serde_json 和 thiserror，增加：

```toml
[dependencies]
tokio = { version = "1", features = ["macros", "rt-multi-thread", "sync", "time"] }
axum = "0.8"

[dev-dependencies]
tempfile = "3"
tower = { version = "0.5", features = ["util"] }
http-body-util = "0.1"
```

`tempfile = "3"` 用于第三周 `store.rs` 里的 JSONL 重启测试：本周 `main.rs` 重新声明 `store` 模块后，这些测试会一起编译；第 5 周曾因未使用而移除该依赖。

本周新增：

```text
src/api.rs
```

主程序只加载 `model`、`store` 和 `api`。此前的 `runtime.rs`、`retry.rs` 和 `cache.rs` 可以保留，但本周入口不加载。

---

## 5. 知识点一：让分页结果可以序列化

### 先理解：Rust 返回值与 HTTP JSON 之间的边界

第三周 `TaskPage` 只是普通 Rust 结构体。Axum 的 `Json(page)` 会调用 serde 将它序列化为 JSON，因此必须实现 `Serialize`。

字段名称会自然映射为：

```json
{
  "items": [],
  "next_cursor": null
}
```

`Task` 和其中的枚举已经支持序列化，本周只需补齐分页容器。

### 完整示例：为分页结果增加 Serialize

在 `src/store.rs` 中修改：

```rust
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct TaskPage {
    pub items: Vec<Task>,
    pub next_cursor: Option<String>,
}
```

### 代码填空 01：为执行记录增加相同能力

在新建的 `src/api.rs` 中先加入：

```rust
use serde::Serialize;
use std::time::Duration;

#[derive(Clone, Debug, ____)]
pub struct ExecutionRecord {
    pub message: String,
    pub elapsed_ms: u128,
}
```

本空使用刚刚给 `TaskPage` 增加的序列化 trait。

`Clone` 用于在释放共享状态锁之后，把查询结果安全地交给 HTTP 响应；`elapsed_ms` 是任务执行耗时，不是 HTTP 请求耗时。

---

## 6. 知识点二：定义共享服务状态

### 先理解：每个请求为什么能看到同一个仓库

Axum 会克隆应用状态并交给不同处理函数。如果直接克隆 `MemoryTaskStore`，每个请求可能拿到不同的 Map，创建后就会查不到。

本周使用两层 Arc：

```text
AppState
  ├─ Arc<tokio::sync::Mutex<AppInner>>
  │    └─ 同一个任务仓库与执行结果表
  └─ Arc<Semaphore>
       └─ 同一组后台执行许可
```

Arc 负责共享所有权，Mutex 负责保护仓库与结果表，Semaphore 负责限制正在执行的任务数量。

### 为什么使用 Tokio Mutex

服务处理函数是 async 的，获取锁使用 `.lock().await`。如果等待锁，当前异步任务会让出执行位置，而不是阻塞整个运行时线程。

但“使用异步锁”不代表可以一直持有它。仓库操作是短小的同步内存操作，完成查询或更新后应立即释放。

### 完整示例：状态结构

在 `src/api.rs` 中加入：

```rust
use crate::store::MemoryTaskStore;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, Semaphore};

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
```

`executions` 与任务历史分开保存：任务模型仍负责业务状态，执行记录负责输出与耗时，避免为了 HTTP 展示频繁修改核心 Task 字段。

---

## 7. 知识点三：实现异步任务执行

### 先理解：等待时不持有共享状态

后台执行分为三个阶段：

```text
取得信号量许可
→ 锁内把任务改为 Running，立即释放锁
→ 不持有锁地异步执行任务
→ 锁内写入终态与执行记录，立即释放锁
```

执行任务期间，其他请求仍可查询和创建任务。若把锁持有到 `sleep().await` 结束，一个 Wait 任务就会阻塞所有仓库访问。

### 完整示例：Echo 与异步 Wait

继续在 `src/api.rs` 中加入：

```rust
use crate::model::{Task, TaskKind, TaskState};
use thiserror::Error;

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
```

这个函数只借用任务，不访问 AppState，因此天然不会携带仓库锁跨越 `.await`。

### 代码填空 02：把异步结果映射为终态

```rust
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
            TaskState::____,
            ExecutionRecord {
                message: error.to_string(),
                elapsed_ms,
            },
        ),
    }
}
```

本空使用已有任务状态枚举中的失败终态。

注意：通过 `POST /tasks` 创建的任务会先经过第三周仓库的 `Task::validate`，`wait` 的 `input` 不是整数时在创建阶段返回 400 `INVALID_TASK`，不会创建任务或进入后台执行；`ExecutionError::InvalidWaitInput` 是直接调用 `execute_task` 或未来其他入口时的防御分支。

---

## 8. 知识点四：在锁内完成状态转换

### 先理解：为什么更新前重新读取任务

后台任务启动时保存了一个 Task 副本，但写入 Running 前仍从仓库读取当前版本。这样可以：

- 确认任务仍然存在；
- 使用仓库中的最新历史；
- 让 `TaskStore::update` 和第一周状态机再次校验转换是否合法。

### 完整示例：设置 Running

继续在 `src/api.rs` 中加入：

```rust
use crate::store::TaskStore;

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
} // inner 在这里释放
```

`.cloned()` 把仓库引用转换为独立 Task，随后才能安全修改历史并交回仓库。锁只覆盖读取、修改和更新，不包含任何任务执行。

### 代码填空 03：写入终态和执行记录

继续加入：

```rust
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

    task.history.push(____);
    inner.store.update(task).map_err(map_store_error)?;

    let previous = inner.executions.insert(id.to_string(), record);
    debug_assert!(previous.is_none(), "同一任务不应重复写入执行记录");

    Ok(())
}
```

本空使用参数中已经传入的最终任务状态。

`HashMap::insert` 返回的旧记录不需要保留，但本周不应出现同 ID 的第二次执行；集成测试会检查最终历史。

---

## 9. 知识点五：使用 Semaphore 限制后台并发

### 先理解：Semaphore 与队列容量的区别

- Semaphore 限制**正在执行**的任务数；
- 有界队列限制**等待中**的任务数；
- 本周等待任务由 Tokio 后台任务承担，数量没有独立的业务队列上限。

因此本周只解决执行并发，不宣称已经实现完整背压。第 10 周会继续处理接收队列和过载拒绝。

### 完整示例：取得许可

```rust
let permit = state.semaphore.acquire().await;
```

许可未获得时，后台任务等待，任务仍保持 Pending。获得许可后才进入 Running。

### 完整示例：后台任务主流程

继续加入：

```rust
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
```

本段为完整参照。`_permit` 一直存活到函数结束，随后自动释放；因此同一个许可只覆盖 Running 后的实际执行过程。

`ApiError` 只实现了 `Debug`，所以日志使用 `{error:?}`；写成 `{error}` 会因缺少 `Display` 而编译失败。

### 为什么变量名是 `_permit`

下划线前缀告诉编译器“有意不直接调用这个变量”。它的作用不是读取内容，而是通过生命周期持有许可。若写成 `state.semaphore.acquire().await;` 并立即丢弃，许可会马上归还，并发限制失效。

---

## 10. 知识点六：定义统一错误响应

### 先理解：HTTP 状态码与业务错误的对应

- 400：请求字段、JSON 或分页参数错误；
- 404：任务不存在；
- 409：任务 ID 已存在；
- 500：服务内部存储或执行状态异常。

统一 JSON 结构：

```json
{
  "code": "TASK_EXISTS",
  "message": "任务 alpha 已存在"
}
```

调用方可以根据稳定的 `code` 编程处理，不必解析人类可读 message。

### 完整示例：错误类型

继续在 `src/api.rs` 中加入：

```rust
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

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
```

### 完整示例：转换成 HTTP 响应

```rust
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
```

### 完整示例：映射第三周存储错误

```rust
use crate::store::StoreError;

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
```

本段没有空位。注意内部错误会写日志，但响应只返回通用描述，避免把文件路径和底层实现细节暴露给客户端。

---

## 11. 知识点七：创建任务并启动后台执行

### 先理解：为什么 `tokio::spawn` 需要 move

后台任务可能比当前 HTTP 请求处理函数活得更久，因此不能借用请求栈上的局部变量。`move` 把 AppState 克隆和 Task 的所有权移入 async block，满足 `'static` 要求。

这里克隆的是 AppState 中的 Arc，不是整个仓库。

### 完整示例：请求与响应模型

```rust
use serde::Deserialize;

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
```

请求只暴露创建任务需要的字段。history 和 dependencies 由服务端设置，客户端不能伪造已经执行过的历史。

### 完整示例：处理 JSON 提取错误

```rust
use axum::extract::{State, rejection::JsonRejection};

async fn create_task(
    State(state): State<AppState>,
    payload: Result<Json<CreateTaskRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<TaskResponse>), ApiError> {
    let Json(request) = payload.map_err(|rejection| ApiError::BadRequest {
        code: "INVALID_JSON",
        message: rejection.body_text(),
    })?;

    // 后续逻辑放在同一个处理函数中。
```

显式接收 `Result<Json<_>, JsonRejection>`，可以把 malformed JSON 也转换为统一 ErrorBody。

### 代码填空 06：保存、启动并返回 202

继续在 `create_task` 中加入：

```rust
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
    tokio::spawn(async ____ {
        run_task(background_state, task).await;
    });

    Ok((StatusCode::____, Json(response)))
}
```

两个空分别使用：

1. 让 async block 取得捕获值所有权的 `move`；
2. 表示“已接受但尚未完成”的 HTTP 状态常量 `ACCEPTED`。

### 三处任务数据分别去了哪里

- 一个副本进入仓库；
- 一个副本进入 POST 响应；
- 原始 task 移入后台执行。

每处都有独立所有权需求，不能用一次借用同时满足后台任务和 HTTP 返回。

---

## 12. 知识点八：实现查询与分页接口

### 完整示例：按 ID 查询

继续在 `src/api.rs` 中加入：

```rust
use axum::extract::Path;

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
```

锁内完成克隆，函数返回前释放锁。响应序列化发生在处理函数之后，不需要持有仓库锁。

### 完整示例：分页请求参数

```rust
#[derive(Deserialize)]
struct ListQuery {
    cursor: Option<String>,
    limit: Option<usize>,
}
```

未提供 limit 时使用 20；cursor 使用第三周任务 ID 游标。

### 代码填空 07：复用游标分页

继续加入：

```rust
use axum::extract::Query;
use axum::extract::rejection::QueryRejection;
use crate::store::TaskPage;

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
        .map_err(____)?;

    Ok(Json(page))
}
```

本空使用刚刚定义的存储错误到 API 错误转换函数。

`as_deref()` 将 `Option<String>` 临时转换成 `Option<&str>`，不复制游标字符串。

查询串本身无法反序列化（例如 `limit=abc`）时，`QueryRejection` 同样映射为统一的结构化 400 `INVALID_QUERY`，而不是 Axum 的默认纯文本错误。

---

## 13. 组装 Router 与 Tokio 主程序

### 先理解：Router 是状态和处理函数的组合

Axum 0.8 使用 `{id}` 表示路径参数。路由本身不创建仓库，仓库在 `AppState::new` 中创建一次，再通过 `.with_state` 共享。

### 完整示例：构建应用

在 `src/api.rs` 末尾加入：

```rust
use axum::routing::{get, post};
use axum::Router;

pub fn router(concurrency: usize) -> Router {
    let state = AppState::new(concurrency);

    Router::new()
        .route("/tasks", post(create_task).get(list_tasks))
        .route("/tasks/{id}", get(get_task))
        .with_state(state)
}
```

### 完整示例：启动服务

将 `src/main.rs` 调整为：

```rust
mod api;
mod model;
// 本周 API 只使用内存仓库；JSONL 仓库与行级错误变体供后续章节和单元测试使用。
#[allow(dead_code)]
mod store;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let concurrency = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "2".to_string())
        .parse::<usize>()?;

    if concurrency == 0 {
        return Err("后台并发数必须大于 0".into());
    }

    let app = api::router(concurrency);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;

    println!("任务 API 已启动：http://127.0.0.1:3000");
    axum::serve(listener, app).await?;

    Ok(())
}
```

`mod store;` 上的 `#[allow(dead_code)]` 用来抑制 `JsonlTaskStore::load` 与 `StoreError::InvalidLine`/`JsonLine` 在命令行目标中的 `dead_code` 告警（本周 API 只使用内存仓库）；这些代码仍由仓库测试和后续章节使用，不需要修改 `store.rs`。

### 代码填空 08：补充 Tokio net feature

`TcpListener` 位于 Tokio 的 net 模块，需要在 `Cargo.toml` 的 Tokio features 中补入：

```toml
tokio = { version = "1", features = ["macros", "rt-multi-thread", "sync", "time", "____"] }
```

本空填写启用 TCP 网络监听能力的 feature 名称 `net`。

---

## 14. 使用教程提供的请求验收

启动：

```bash
cargo run -- 2
```

### 创建 Echo 任务

```powershell
$body = @{
    id = "echo-a"
    kind = "echo"
    input = "hello"
} | ConvertTo-Json

Invoke-RestMethod `
  -Method Post `
  -Uri "http://127.0.0.1:3000/tasks" `
  -ContentType "application/json" `
  -Body $body
```

预期 HTTP 202，任务历史只有 Pending。

### 查询最终状态

```powershell
Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks/echo-a"
```

预期历史为：

```text
Pending → Running → Succeeded
```

execution.message 为 `hello`。

### 创建 Wait 与 Fail

```powershell
$wait = @{ id = "wait-a"; kind = "wait"; input = "30" } | ConvertTo-Json
$fail = @{ id = "fail-a"; kind = "fail"; input = "expected" } | ConvertTo-Json

Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:3000/tasks" -ContentType "application/json" -Body $wait
Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:3000/tasks" -ContentType "application/json" -Body $fail
```

预期：

- wait-a 最终 Succeeded；
- fail-a 最终 Failed；
- 服务仍继续响应其他请求。

### 分页查询

```powershell
Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks?limit=2"
Invoke-RestMethod -Uri "http://127.0.0.1:3000/tasks?limit=2&cursor=echo-a"
```

第一页游标是实际返回的最后一项 ID，不是固定值；请把第一页输出中的 `next_cursor` 用于第二页。

### 异常验收

- 重复 POST 相同 ID：409 `TASK_EXISTS`；
- GET 未知 ID：404 `TASK_NOT_FOUND`；
- `limit=0`：400 `INVALID_LIMIT`；
- `limit=abc`：400 `INVALID_QUERY`；
- 缺少 id 或 kind：400 `INVALID_JSON`；
- Wait 的 input 不是整数：POST 返回 400 `INVALID_TASK`，任务不会被创建，服务仍正常响应（随后 GET 该 ID 返回 404 `TASK_NOT_FOUND`）。

---

## 15. 使用 Tower 测试 API

### 先理解：为什么不需要启动真实端口

Router 本身就是可接收 Request、返回 Response 的服务。Tower 的 `oneshot` 可以直接把请求送进 Router：

- 不占用 3000 端口；
- 不依赖本机防火墙；
- 测试可以并行运行；
- 仍能验证路由、状态码和 JSON 响应。

### 测试一：创建、重复冲突与最终查询

在 `src/api.rs` 末尾加入：

```rust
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
}
```

### 测试二：结构化 400 与 404

在同一个测试模块末尾、最后一个 `}` 之前加入：

```rust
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
```

### 测试三：失败任务不会摧毁服务

继续加入：

```rust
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
```

这个测试检查失败后服务仍可列出任务；任务最终历史由第一组测试中的轮询模式验证。

---

## 16. 并发与状态不变量

### 核心不变量

- 一个任务 ID 在仓库中最多存在一次；
- 客户端不能指定 history，初始状态只能是 Pending；
- 取得执行许可后才允许进入 Running；
- Running 后只能进入 Succeeded 或 Failed；
- 任务执行期间不持有仓库锁；
- 一个后台任务持有一个 Semaphore 许可，并在结束时释放；
- 查询结果在锁内克隆，锁外序列化；
- 单个任务失败不会终止 Router 或 Tokio 运行时；
- 列表顺序由 BTreeMap 的任务 ID 决定。

### 并发与资源边界

设后台并发上限为 \(c\)：

- 正在执行的任务数不超过 \(c\)；
- 等待许可的任务保持 Pending；
- 内存仓库仍保存全部任务，存储空间为 \(O(n)\)；
- 执行结果表同样为 \(O(n)\)；
- 单次列表最多返回 `limit` 项，响应空间为 \(O(limit)\)。

### 本周没有解决的问题

- 等待后台任务数量没有独立上限，因此还不是完整背压；
- 进程重启后任务与执行结果消失；
- 不支持主动取消、超时和事件推送；
- Wait 的超大整数会造成长时间等待，第 8 周加入超时与取消；
- 当前失败任务不会自动重试，本周聚焦 HTTP 与异步状态流；
- 多实例部署时，各进程内存仓库互不一致。

---

## 17. 常见误区检查

### “用了 tokio::spawn，是否一定会多线程并行？”

不一定。是否并行取决于运行时线程、任务是否阻塞和调度情况。`spawn` 的核心保证是独立调度，不是承诺每个任务独占线程。

### “tokio::sync::Mutex 是否可以在 await 期间一直持有？”

技术上某些场景可以编译，但本周仓库锁没有必要跨越执行等待。锁时间越短，其他请求越能及时访问仓库。

### “为什么不用 std::thread::sleep？”

它会阻塞运行时工作线程。Tokio sleep 使用计时器，等待期间可以调度其他异步任务。

### “POST 返回 202 是否表示任务成功？”

只表示已接受。最终成功或失败必须查询任务状态。

### “能否让 POST 直接返回执行结果？”

可以做同步 API，但会把请求生命周期与任务执行绑定。本周刻意采用异步任务模式。

### “Semaphore 是否等于任务队列？”

不是。Semaphore 只控制许可数量，不提供有界等待队列、优先级或过载拒绝。

---

## 18. 本周语法与项目功能对应

| Rust / Tokio / Axum 能力 | 本周项目用途 |
|---|---|
| `async fn` / `.await` | 异步等待锁、计时器和网络监听 |
| `#[tokio::main]` | 启动多线程 Tokio 运行时 |
| `tokio::spawn` | HTTP 返回后独立执行任务 |
| `move` async block | 将状态与任务所有权移入后台 |
| `Arc` | 请求和后台任务共享应用状态 |
| Tokio `Mutex` | 异步环境中保护内存仓库 |
| `Semaphore` | 限制正在执行的后台任务数 |
| `Json<T>` / serde | 请求解析和响应序列化 |
| `IntoResponse` | 统一结构化错误响应 |
| `Router` / 路径提取 | 创建、查询与分页接口 |
| Tower `oneshot` | 不启动真实端口测试 HTTP 服务 |

---

## 19. 本周验收清单

### 功能与状态

- [ ] 所有 `____` 均已补全；
- [ ] POST 成功返回 202，而不是 200 或等待执行结束；
- [ ] Echo 最终历史为 Pending → Running → Succeeded；
- [ ] Fail 最终进入 Failed，服务仍可响应；
- [ ] Wait 使用 Tokio sleep；
- [ ] 重复 ID 返回 409 和 TASK_EXISTS；
- [ ] 未知 ID 返回 404 和 TASK_NOT_FOUND；
- [ ] limit=0 返回 400 和 INVALID_LIMIT；
- [ ] 分页使用第三周游标规则。

### Rust 与异步知识

- [ ] 能解释 async、await、spawn 与多线程的区别；
- [ ] 能解释 Arc 克隆没有复制整个仓库；
- [ ] 能说明为什么执行期间不能持有仓库锁；
- [ ] 能解释 Semaphore 与队列的区别；
- [ ] 能解释 `_permit` 为什么不能立即丢弃；
- [ ] 能解释后台 async block 为什么需要 move；
- [ ] 能区分 202 接受与任务最终成功。

### 工程验收

- [ ] `cargo test` 的 17 项测试全部通过（`model` 11 项 + `store` 3 项 + `api` 3 项）；
- [ ] `cargo fmt --check` 通过；
- [ ] `cargo clippy --all-targets -- -D warnings` 通过；
- [ ] API 测试不占用真实 3000 端口；
- [ ] 没有使用 std::thread::sleep 代替 Tokio sleep；
- [ ] 没有把仓库锁移动到 execute_task 的 await 之外还继续持有。

---

## 20. 最终交付物

```text
week07-async-task-api/
├── Cargo.toml
├── examples/
│   ├── cycle-tasks.jsonl
│   ├── dag-tasks.jsonl
│   ├── duplicate-dependency.jsonl
│   ├── invalid-tasks.jsonl
│   ├── self-dependency.jsonl
│   ├── store.jsonl
│   ├── tasks.jsonl
│   └── unknown-dependency.jsonl
└── src/
    ├── main.rs
    ├── model.rs
    ├── store.rs
    ├── api.rs
    ├── inspector.rs       # 复制保留，本周入口不加载
    ├── graph.rs           # 复制保留，本周入口不加载
    ├── cache.rs           # 复制保留，本周入口不加载
    ├── runtime.rs         # 复制保留，本周入口不加载
    └── retry.rs           # 复制保留，本周入口不加载
```

下一周将增加任务超时、主动取消、SSE/WebSocket 事件推送和有序关闭，重点学习 `select!`、取消传播、Pin 的基本作用以及客户端断开后的资源清理。
