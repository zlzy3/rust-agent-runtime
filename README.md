# Rust AI 任务执行器 · 16 周实战教程

[English](README.en.md) | 中文

以一条持续演进的 **AI 任务执行器** 为主线，从 JSONL 任务检查器起步，逐步加入 DAG 调度、泛型存储、LRU 缓存、多线程/异步执行、重试、HTTP API、取消与事件推送、限流熔断、背压停机、崩溃恢复、哈希链审计、多模式扫描、PyO3 扩展、模型 Provider 与语义检索，最终整合为可离线演示的 `week16-ai-agent-runtime`。

每个目录包含一篇教程文档和一个可独立运行的 Cargo 项目；所有演示均使用离线 Mock，不依赖外部付费 API。

## 目录结构

```text
Rust实战教学/
├── 教程目录.md                         # 16 周课程总目录与交付标准
├── 00-开篇/
│   └── 00-系列开篇与环境准备.md         # 环境搭建与工具链检查
├── 01-JSONL 任务检查器/
│   ├── 第01周-JSONL任务检查器.md
│   └── week01-task-inspector/          # 解析、校验、状态机与统计
├── 02-DAG 拓扑调度器/
│   ├── 第02周-DAG拓扑调度器.md
│   └── week02-dag-scheduler/           # Kahn 拓扑排序与循环依赖检测
├── 03-泛型任务仓库/
│   ├── 第03周-泛型任务仓库.md
│   └── week03-task-store/              # TaskStore trait、内存/JSONL 存储、游标分页
├── 04-带 LRU 缓存的任务查询器/
│   ├── 第04周-带LRU缓存的任务查询器.md
│   └── week04-lru-query/               # HashMap + VecDeque LRU 缓存
├── 05-多线程任务执行器/
│   ├── 第05周-多线程任务执行器.md
│   └── week05-thread-runtime/          # 有界队列 + 工作线程 + 统计
├── 06-延迟重试调度器/
│   ├── 第06周-延迟重试调度器.md
│   └── week06-retry-scheduler/         # BinaryHeap 最小堆、指数退避与抖动
├── 07-异步任务 API/
│   ├── 第07周-异步任务API.md
│   └── week07-async-task-api/          # Tokio + Axum 任务 HTTP 服务
├── 08-异步取消与事件推送/
│   ├── 第08周-异步取消与事件推送.md
│   └── week08-cancel-events/           # 超时/取消、SSE 事件、优雅停机
├── 09-限流与熔断客户端/
│   ├── 第09周-限流与熔断客户端.md
│   └── week09-resilient-client/        # 令牌桶、滑动窗口、熔断状态机
├── 10-背压与优雅停机服务/
│   ├── 第10周-背压与优雅停机服务.md
│   └── week10-backpressure-server/     # 有界队列、拒绝/背压对比、指标
├── 11-崩溃恢复与幂等执行器/
│   ├── 第11周-崩溃恢复与幂等执行器.md
│   └── week11-recovery-runtime/        # SQLite 事务、幂等键、故障注入与恢复
├── 12-哈希链审计工具/
│   ├── 第12周-哈希链审计工具.md
│   └── week12-audit-chain/             # SHA-256 哈希链、篡改检测与回放
├── 13-多模式日志扫描器/
│   ├── 第13周-多模式日志扫描器.md
│   └── week13-log-scanner/             # 朴素匹配 vs Aho-Corasick，Criterion 基准
├── 14-把 Rust 性能交给 Python 调用/
│   ├── 第14周-把Rust性能交给Python调用.md
│   └── week14-python-scanner/          # PyO3 扩展 + Python 示例/测试/基准
├── 15-模型 Provider 与可回放 CLI/
│   ├── 第15周-模型Provider与可回放CLI.md
│   └── week15-model-provider-cli/      # 统一 Provider、结构化输出、日志回放
└── 16-本地语义检索与 AI 任务执行器/
    ├── 第16周-本地语义检索与AI任务执行器.md
    └── week16-ai-agent-runtime/        # 向量检索 + SQLite + 审计 + 并发执行
```

## 环境要求

- **Rust stable**（各项目使用 `edition = "2024"`），包含 `rustfmt` 与 `clippy`；安装与检查方法见 `00-开篇/00-系列开篇与环境准备.md`。
- **Python 3.9+**（仅第 14 周需要，另需在虚拟环境中安装 `maturin`）。
- 各周依赖由各自的 `Cargo.toml` 声明，首次构建需要能访问 crates.io（或已配置镜像）。

## 每周项目与运行命令

先进入对应项目目录（如 `cd "01-JSONL 任务检查器/week01-task-inspector"`），再执行下表中的命令。

| 周次 | 项目 | 核心内容 | 演示命令 | 测试数 |
| --- | --- | --- | --- | --- |
| 01 | `week01-task-inspector` | JSONL 解析、状态机、逐行错误聚合 | `cargo run -- examples/tasks.jsonl` | 17 |
| 02 | `week02-dag-scheduler` | Kahn 拓扑排序、循环依赖检测 | `cargo run -- examples/dag-tasks.jsonl` | 23 |
| 03 | `week03-task-store` | `TaskStore` trait、游标分页、内存/JSONL 存储 | `cargo run -- memory` 或 `cargo run -- jsonl examples/store.jsonl` | 14 |
| 04 | `week04-lru-query` | LRU 缓存与命中/淘汰统计 | `cargo run -- memory` 或 `cargo run -- jsonl examples/store.jsonl` | 18 |
| 05 | `week05-thread-runtime` | 多线程、有界队列、执行统计 | `cargo run -- 3 2`（工作线程数、队列容量） | 15 |
| 06 | `week06-retry-scheduler` | 最小堆调度、指数退避与重试统计 | `cargo run -- 3 2` | 20 |
| 07 | `week07-async-task-api` | Tokio + Axum 任务 HTTP API | `cargo run -- 2`（最大并发），监听 `127.0.0.1:3000` | 17 |
| 08 | `week08-cancel-events` | 超时/取消、SSE 事件推送、有序关闭 | `cargo run -- 2 100`（并发数、超时毫秒） | 21 |
| 09 | `week09-resilient-client` | 令牌桶、滑动窗口、熔断状态机 | `cargo run` | 7 |
| 10 | `week10-backpressure-server` | 拒绝 vs 背压压测、指标、优雅停机 | `cargo run -- load` 或 `cargo run -- serve` | 5 |
| 11 | `week11-recovery-runtime` | SQLite 事务、幂等执行、崩溃恢复 | `cargo run -- execute order-42 Rust` | 6 |
| 12 | `week12-audit-chain` | SHA-256 哈希链、完整性验证、回放 | `cargo run -- demo` | 8 |
| 13 | `week13-log-scanner` | 朴素多模式匹配 vs Aho-Corasick | `cargo run -- demo`；基准 `cargo bench` | 5 |
| 14 | `week14-python-scanner` | PyO3 扩展供 Python 调用 | 见下方第 14 周说明 | 5 + 6 |
| 15 | `week15-model-provider-cli` | 统一 Provider、结构化输出、回放校验 | `cargo run -- demo` | 6 |
| 16 | `week16-ai-agent-runtime` | 检索 + 执行 + 恢复 + 审计整合 | `cargo run -- demo` | 8 |

第 1、2 周对非法输入会返回非零退出码（`2` / `3`），这是教程预期的行为，不是构建失败；使用 `cargo run -q` 或直接运行可执行文件可避免 Cargo 附带输出。

## 统一质量检查

在每个项目目录中执行：

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

每周教程的“自动检查与本周验收”章节列出了测试的运行方法与预期结果，不重复展示测试源码。

## 特殊运行说明

- **第 7 周**：启动后监听 `http://127.0.0.1:3000`，提供 `POST /tasks`、`GET /tasks`、`GET /tasks/{id}` JSON 接口；无交互网页。
- **第 8 周**：在第 7 周基础上增加 `POST /tasks/{id}/cancel` 与 `GET /events`（SSE 事件流），`Ctrl+C` 触发有序关闭。
- **第 10 周**：`cargo run -- load` 对比 `reject` 与 `backpressure` 两种提交模式的压测结果；`cargo run -- serve` 监听 `127.0.0.1:3000`，提供 `POST /jobs` 与 `GET /metrics`。
- **第 11 周**：数据库文件 `week11-recovery.db` 生成在项目目录；支持 `execute <key> <input> [before-claim|after-claim|before-result|after-result]`、`recover`、`list`。
- **第 12 周**：`append <actor> <action> <task_id> <payload>`、`verify`、`replay`、`demo`；会在项目目录生成 `week12-audit.jsonl` 及 `.head` 文件。
- **第 13 周**：`cargo run -- scan <naive|aho> <text> <patterns...>` 可指定算法与关键词；`cargo bench` 运行 Criterion 基准。
- **第 14 周**（在 `week14-python-scanner` 目录）：

  ```powershell
  python -m venv .venv
  .venv\Scripts\python -m ensurepip --upgrade
  .venv\Scripts\python -m pip install --upgrade pip maturin
  .venv\Scripts\maturin develop --release
  .venv\Scripts\python python/example.py
  .venv\Scripts\python -m unittest python/test_api.py
  .venv\Scripts\python python/benchmark.py
  ```

  macOS/Linux 将 `.venv\Scripts\` 替换为 `.venv/bin/`。
- **第 15 周**：`cargo run -- replay` 复用 `week15-demo-journal.json` 校验回放结果；`cargo run -- live "<prompt>"` 为真实 HTTP Provider 入口，需要设置 `MODEL_BASE_URL`、`MODEL_API_KEY`、`MODEL_NAME` 环境变量，并将调用记录写入 `week15-live-journal.json`；无网络时可继续使用 `demo` / `replay`。
- **第 16 周**：`cargo run -- demo` 演示崩溃后重启恢复、幂等完成与审计验证，预期输出含 2 条恢复结果、0 条重复执行、8 条审计事件。

## 文档约定

- `教程目录.md` 为课程总纲；每周目录下的 `第NN周-*.md` 为对应周的完整教程（项目目标、语法、算法、实现步骤、验收清单）。
- 各周项目按教程逐步演进，同时保留为独立 crate；后续章节不会破坏此前项目的运行与测试。
- `00-开篇/00-系列开篇与环境准备.md` 说明工具链安装、镜像配置与首个工程的构建验证。
