# Rust AI Agent Runtime · A 16-Week Hands-On Tutorial

[中文](README.md) | English

Build a continuously evolving **AI task runtime** in Rust. Starting from a JSONL task inspector, the series adds DAG scheduling, generic storage, LRU caching, multi-threaded and async execution, retries, an HTTP API, cancellation and event streaming, rate limiting and circuit breaking, backpressure and graceful shutdown, crash recovery, hash-chain auditing, multi-pattern scanning, a PyO3 extension, a model provider with replay, and semantic retrieval — culminating in `week16-ai-agent-runtime`, an offline-demo-ready AI task runtime.

Each week contains a full tutorial and a standalone Cargo project. All demos rely on offline mocks and require no paid APIs.

## Repository Layout

```text
rust-agent-runtime/
├── 教程目录.md                          # Course syllabus and deliverables
├── 00-开篇/
│   └── 00-系列开篇与环境准备.md          # Toolchain setup and environment check
├── 01-JSONL 任务检查器/
│   ├── 第01周-JSONL任务检查器.md
│   └── week01-task-inspector/          # Parsing, validation, state machine, stats
├── 02-DAG 拓扑调度器/
│   ├── 第02周-DAG拓扑调度器.md
│   └── week02-dag-scheduler/           # Kahn topological sort and cycle detection
├── 03-泛型任务仓库/
│   ├── 第03周-泛型任务仓库.md
│   └── week03-task-store/              # TaskStore trait, memory/JSONL stores, cursor paging
├── 04-带 LRU 缓存的任务查询器/
│   ├── 第04周-带LRU缓存的任务查询器.md
│   └── week04-lru-query/               # HashMap + VecDeque LRU cache
├── 05-多线程任务执行器/
│   ├── 第05周-多线程任务执行器.md
│   └── week05-thread-runtime/          # Bounded queue, worker threads, statistics
├── 06-延迟重试调度器/
│   ├── 第06周-延迟重试调度器.md
│   └── week06-retry-scheduler/         # BinaryHeap scheduler, exponential backoff, jitter
├── 07-异步任务 API/
│   ├── 第07周-异步任务API.md
│   └── week07-async-task-api/          # Tokio + Axum task HTTP service
├── 08-异步取消与事件推送/
│   ├── 第08周-异步取消与事件推送.md
│   └── week08-cancel-events/           # Timeouts/cancellation, SSE events, graceful shutdown
├── 09-限流与熔断客户端/
│   ├── 第09周-限流与熔断客户端.md
│   └── week09-resilient-client/        # Token bucket, sliding window, circuit breaker
├── 10-背压与优雅停机服务/
│   ├── 第10周-背压与优雅停机服务.md
│   └── week10-backpressure-server/     # Bounded queue, reject vs. backpressure, metrics
├── 11-崩溃恢复与幂等执行器/
│   ├── 第11周-崩溃恢复与幂等执行器.md
│   └── week11-recovery-runtime/        # SQLite transactions, idempotency keys, crash points
├── 12-哈希链审计工具/
│   ├── 第12周-哈希链审计工具.md
│   └── week12-audit-chain/             # SHA-256 hash chain, tamper detection, replay
├── 13-多模式日志扫描器/
│   ├── 第13周-多模式日志扫描器.md
│   └── week13-log-scanner/             # Naive vs. Aho-Corasick, Criterion benchmarks
├── 14-把 Rust 性能交给 Python 调用/
│   ├── 第14周-把Rust性能交给Python调用.md
│   └── week14-python-scanner/          # PyO3 extension + Python examples/tests/benchmarks
├── 15-模型 Provider 与可回放 CLI/
│   ├── 第15周-模型Provider与可回放CLI.md
│   └── week15-model-provider-cli/      # Provider abstraction, structured output, replay
└── 16-本地语义检索与 AI 任务执行器/
    ├── 第16周-本地语义检索与AI任务执行器.md
    └── week16-ai-agent-runtime/        # Vector search + SQLite + audit + concurrent runtime
```

> The tutorial documents are written in Chinese. Directory and document names are kept as-is.

## Requirements

- **Rust stable** (all projects use `edition = "2024"`), including `rustfmt` and `clippy`. See `00-开篇/00-系列开篇与环境准备.md` for installation and verification.
- **Python 3.9+** (only needed for Week 14, along with `maturin` installed inside a virtual environment).
- Dependencies are declared in each project's `Cargo.toml`; the first build requires access to crates.io (or a configured mirror).

## Weekly Projects and Commands

Enter the corresponding project directory first (e.g. `cd "01-JSONL 任务检查器/week01-task-inspector"`), then run the command in the table.

| Week | Project | Highlights | Demo command | Tests |
| --- | --- | --- | --- | --- |
| 01 | `week01-task-inspector` | JSONL parsing, state machine, per-line error aggregation | `cargo run -- examples/tasks.jsonl` | 17 |
| 02 | `week02-dag-scheduler` | Kahn topological sort, cycle detection | `cargo run -- examples/dag-tasks.jsonl` | 23 |
| 03 | `week03-task-store` | `TaskStore` trait, cursor pagination, memory/JSONL stores | `cargo run -- memory` or `cargo run -- jsonl examples/store.jsonl` | 14 |
| 04 | `week04-lru-query` | LRU cache with hit/eviction statistics | `cargo run -- memory` or `cargo run -- jsonl examples/store.jsonl` | 18 |
| 05 | `week05-thread-runtime` | Worker threads, bounded queue, execution statistics | `cargo run -- 3 2` (workers, queue capacity) | 15 |
| 06 | `week06-retry-scheduler` | Min-heap scheduling, exponential backoff, retry stats | `cargo run -- 3 2` | 20 |
| 07 | `week07-async-task-api` | Tokio + Axum task HTTP API | `cargo run -- 2` (max concurrency), listens on `127.0.0.1:3000` | 17 |
| 08 | `week08-cancel-events` | Timeouts/cancellation, SSE push, graceful shutdown | `cargo run -- 2 100` (concurrency, timeout ms) | 21 |
| 09 | `week09-resilient-client` | Token bucket, sliding window, circuit breaker state machine | `cargo run` | 7 |
| 10 | `week10-backpressure-server` | Reject vs. backpressure load demo, metrics, graceful shutdown | `cargo run -- load` or `cargo run -- serve` | 5 |
| 11 | `week11-recovery-runtime` | SQLite transactions, idempotent execution, crash recovery | `cargo run -- execute order-42 Rust` | 6 |
| 12 | `week12-audit-chain` | SHA-256 hash chain, integrity verification, replay | `cargo run -- demo` | 8 |
| 13 | `week13-log-scanner` | Naive multi-pattern matching vs. Aho-Corasick | `cargo run -- demo`; benchmark with `cargo bench` | 5 |
| 14 | `week14-python-scanner` | PyO3 extension callable from Python | See Week 14 notes below | 5 + 6 |
| 15 | `week15-model-provider-cli` | Unified provider, structured output, replay validation | `cargo run -- demo` | 6 |
| 16 | `week16-ai-agent-runtime` | Search + execution + recovery + audit integration | `cargo run -- demo` | 8 |

Weeks 1 and 2 intentionally return non-zero exit codes (`2` / `3`) for invalid input. That is expected behavior, not a build failure; use `cargo run -q` or run the built binary directly to avoid Cargo's extra output.

## Quality Checks

Run the following in each project directory:

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

Each tutorial's “自动检查与本周验收” (Automated Checks and Weekly Acceptance) section describes how to run the tests and the expected results; test source code is not duplicated there.

## Notes for Specific Weeks

- **Week 7**: After startup, listens on `http://127.0.0.1:3000` and exposes `POST /tasks`, `GET /tasks`, and `GET /tasks/{id}` JSON endpoints. There is no interactive web UI.
- **Week 8**: Adds `POST /tasks/{id}/cancel` and `GET /events` (SSE stream) on top of Week 7. `Ctrl+C` triggers a graceful shutdown.
- **Week 10**: `cargo run -- load` compares load-test results for `reject` and `backpressure` submit modes; `cargo run -- serve` listens on `127.0.0.1:3000` and exposes `POST /jobs` and `GET /metrics`.
- **Week 11**: The SQLite file `week11-recovery.db` is created in the project directory. Supported commands: `execute <key> <input> [before-claim|after-claim|before-result|after-result]`, `recover`, and `list`.
- **Week 12**: Commands: `append <actor> <action> <task_id> <payload>`, `verify`, `replay`, and `demo`. Running them creates `week12-audit.jsonl` and its `.head` file in the project directory (ignored by Git).
- **Week 13**: `cargo run -- scan <naive|aho> <text> <patterns...>` selects the algorithm and keywords; `cargo bench` runs Criterion benchmarks.
- **Week 14** (run inside `week14-python-scanner`):

  ```powershell
  python -m venv .venv
  .venv\Scripts\python -m ensurepip --upgrade
  .venv\Scripts\python -m pip install --upgrade pip maturin
  .venv\Scripts\maturin develop --release
  .venv\Scripts\python python/example.py
  .venv\Scripts\python -m unittest python/test_api.py
  .venv\Scripts\python python/benchmark.py
  ```

  On macOS/Linux, replace `.venv\Scripts\` with `.venv/bin/`.
- **Week 15**: `cargo run -- replay` reuses `week15-demo-journal.json` to validate replay results. `cargo run -- live "<prompt>"` calls a real HTTP provider and requires the `MODEL_BASE_URL`, `MODEL_API_KEY`, and `MODEL_NAME` environment variables; it writes the call journal to `week15-live-journal.json`. Without network access, use `demo` or `replay`.
- **Week 16**: `cargo run -- demo` demonstrates crash recovery, idempotent completion, and audit verification. Expected output: 2 recovered results, 0 duplicate executions, and 8 audit events.

## Documentation Conventions

- `教程目录.md` is the course syllabus; each weekly `第NN周-*.md` is the full tutorial for that week (goals, Rust syntax, algorithms, implementation steps, and acceptance checklist).
- The weekly projects evolve step by step while remaining independent crates; later weeks do not break earlier demos or tests.
- `00-开篇/00-系列开篇与环境准备.md` covers toolchain installation, mirror configuration, and building the first project.
