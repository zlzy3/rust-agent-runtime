# 第 01 周：JSONL 任务检查器

> 本周目标：完成一个可以独立运行的 Rust 命令行项目，读取 JSONL 任务文件，检查任务字段、参数和状态历史，输出统计报告与逐行错误。

## 1. 本周要交付什么

项目名：`week01-task-inspector`

最终运行方式：

```bash
cargo run -- examples/tasks.jsonl
```

最终能力：

- 逐行读取 JSONL 文件；
- 校验必需字段、未知字段和枚举取值；
- 检查空 ID、重复 ID 和 `wait` 参数；
- 校验任务状态历史；
- 输出有效任务数、最终状态分布和全部行级错误；
- 单行损坏时继续检查后续行；
- 使用退出码区分文件错误和数据错误。

## 2. 本周怎样练

每节采用同一结构：

1. 教程给出一段完整示例；
2. 下一段同构代码留出 `____`；
3. 根据空位前的定义、对照表或完整示例补全代码；
4. 阅读代码附近的关键知识讲解；
5. 使用教程给出的数据运行检查。

**测试输入和预期结果全部由教程提供。人工需要完成的是代码填空，不是另外设计测试数据。**

**填空原则：每个空位所需的名称、规则或写法，都必须在当前空位之前出现过；没有介绍过的语法和 API 不挖空。**

`____` 补全前项目不能编译，这是预期行为；不要删除函数或测试来绕过错误。

---

## 3. 创建项目与输入契约

```bash
cargo new week01-task-inspector
cd week01-task-inspector
```

修改 `Cargo.toml`：

```toml
[package]
name = "week01-task-inspector"
version = "0.1.0"
edition = "2024"

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
```

每一行任务使用以下格式：

```json
{"id":"task-001","kind":"echo","input":"hello rust","history":["pending","running","succeeded"]}
```

| 字段 | 类型 | 约束 |
| --- | --- | --- |
| `id` | 字符串 | 非空，文件内不能重复 |
| `kind` | 字符串 | `echo`、`wait`、`fail` |
| `input` | 字符串 | `wait` 必须是非负整数毫秒 |
| `history` | 状态数组 | 非空，从 `pending` 开始，转换必须合法 |

状态转换只有：

```text
pending -> running
running -> succeeded
running -> failed
```

---

## 4. 知识点一：用枚举限制合法取值

### 完整示例：任务类型

创建 `src/model.rs`，输入：

```rust
use serde::Deserialize;

// Deserialize：允许 serde 从 JSON 字符串构造枚举。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Echo,
    Wait,
    Fail,
}
```

### 代码填空 01：补全任务状态

先读取状态对照表。后续所有状态名和字符串映射都以此为准：

| 含义 | Rust 枚举变体 | JSON 字符串 |
| --- | --- | --- |
| 已创建，等待执行 | `Pending` | `"pending"` |
| 正在执行 | `Running` | `"running"` |
| 执行成功，终态 | `Succeeded` | `"succeeded"` |
| 执行失败，终态 | `Failed` | `"failed"` |

`TaskState` 还需要作为 `HashMap` 的键，因此 derive 中完整保留 `Hash`。本空只练习刚刚列出的状态命名，不引入新语法：

```rust
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Running,
    // 对照上表，依次补全“执行成功”和“执行失败”。
    ____,
    ____,
}
```

**填空依据已经给足：两个空依次填写表中“执行成功”和“执行失败”对应的 Rust 枚举变体。**

### 关键知识：为什么不用字符串保存状态

使用 `String` 时，`"succeded"`、`"PENDING"` 和 `"unknown"` 都能进入业务代码。使用枚举后：

- 合法取值直接写在类型定义中；
- JSON 中的未知值会在反序列化时被拒绝；
- 后续 `match` 能检查是否遗漏某个变体；
- `snake_case` 将 Rust 的 `Pending` 映射为 JSON 的 `"pending"`。

---

## 5. 知识点二：把状态机写成转换表

### 代码填空 02：补全转换表与字符串映射

下面的 `matches!` 已给出两条合法转换；最后一个空组表示“正在执行的任务可以执行失败”：

```rust
impl TaskState {
    pub fn can_transition_to(self, next: Self) -> bool {
        use TaskState::{Failed, Pending, Running, Succeeded};

        matches!(
            (self, next),
            (Pending, Running)
                | (Running, Succeeded)
                | (____, ____)
        )
    }
}
```

再补全字符串映射：

```rust
impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => ____,
            Self::Succeeded => ____,
            Self::Failed => ____,
        }
    }
}
```

最后加入教程给出的 `Display` 实现：

```rust
use std::fmt;

impl fmt::Display for TaskState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
```

### 关键知识：检查的是“边”，不是单个状态

`current.can_transition_to(next)` 判断 `current -> next` 是否存在。

即使 `succeeded` 是合法状态，`pending -> succeeded` 仍然非法；没有列出的组合全部返回 `false`，所以终态不能继续转换。

`Display` 中的 `&self` 表示只借用状态进行输出，不取得外部对象的所有权。

---

## 6. 知识点三：让结构体拥有任务数据

### 完整示例：拥有所有权的字段

`id` 是任务自己持有的字符串：

```rust
pub id: String
```

任务释放时，`id` 也随之释放，不依赖原始 JSON 行。

同样，`input` 也是任务需要独立持有的字符串，所以使用与 `id` 相同的 `String`；`history` 则是一组 `TaskState`，所以使用 `Vec<TaskState>`。下面的空只用于重复这两项刚刚明确的类型。

### 代码填空 03：补全 `Task`

```rust
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub kind: TaskKind,
    pub input: ____,
    pub history: Vec<____>,
}
```

提示：

- `input` 需要由任务独立持有，不能使用临时字符串引用；
- `history` 中保存的是本周定义的状态类型。

### 关键知识：`Task` 为什么不能依赖原始行

解析完成后，`Task` 会脱离原始 JSON 文本继续存在，因此：

- `id` 和 `input` 使用拥有所有权的 `String`；
- `history` 使用拥有所有权的 `Vec<TaskState>`；
- `deny_unknown_fields` 让字段拼写错误和额外字段直接成为解析错误。

---

## 7. 知识点四：借用任务进行校验

### 完整示例：空 ID 校验

```rust
if self.id.trim().is_empty() {
    return Err("任务 ID 不能为空".to_string());
}
```

这里只读取 `self.id`，不会移动它。

### 代码填空 04：补全 `Task` 方法

填空前先明确两个已经会重复使用的写法：

- 校验 `wait` 参数时统一使用 `u64` 解析非负整数毫秒；
- `Vec::last()` 返回 `Option<&T>`，对于已经实现 `Copy` 的 `TaskState`，使用 `.copied()` 可得到 `Option<TaskState>`。

```rust
impl Task {
    // &self：只借用任务，调用方在校验后仍然拥有任务。
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("任务 ID 不能为空".to_string());
        }

        // 使用无符号整数，同时排除负数和非数字。
        if self.kind == TaskKind::Wait && self.input.parse::<____>().is_err() {
            return Err("wait 任务的 input 必须是非负整数毫秒".to_string());
        }

        // 传入任务的历史字段，并用 ? 传播校验错误。
        validate_history(&self.____)?;
        Ok(())
    }

    pub fn final_state(&self) -> Option<TaskState> {
        // 将 Option<&TaskState> 转换为 Option<TaskState>。
        self.history.last().____()
    }
}
```

提示：

- 非负整数类型使用 `u64`；
- 历史字段名与 `Task` 定义一致；
- 状态是小型可复制枚举，使用将引用复制为值的方法。

### 关键知识：`Result` 与 `Option` 不混用

- `validate` 返回 `Result`：操作可能失败，并带有失败原因；
- `final_state` 返回 `Option`：最终状态可能不存在，但这不是一次“失败操作”；
- `&self` 让校验只借用任务，不消耗任务所有权；
- `?` 遇到 `Err` 会立即返回，不再继续执行。

---

## 8. 知识点五：逐条校验状态历史

### 完整示例：取出切片第一项

```rust
let Some((&first, remaining)) = history.split_first() else {
    return Err("history 不能为空".to_string());
};
```

`split_first` 将切片拆成第一项和剩余切片；`let-else` 处理空切片。

### 代码填空 05：补全状态机循环

填空前先明确循环结构：

- `first` 是已经确认合法的起点，所以 `current` 从 `first` 开始；
- `remaining` 是第一项之后的切片，所以写成 `for &next in remaining`；
- 上一节已经实现 `can_transition_to(next)`；
- 当前转换合法后，下一个待检查的 `current` 就是 `next`。

```rust
pub fn validate_history(history: &[TaskState]) -> Result<(), String> {
    let Some((&first, remaining)) = history.split_first() else {
        return Err("history 不能为空".to_string());
    };

    if first != TaskState::Pending {
        return Err("history 必须从 pending 开始".to_string());
    }

    // current 始终是“已经校验通过的最后一个状态”。
    let mut current = ____;

    for &next in ____ {
        if !current.____(next) {
            return Err(format!("非法状态转换：{current} -> {next}"));
        }

        // 只有当前转换合法，才推进 current。
        current = ____;
    }

    Ok(())
}
```

### 关键知识：为什么参数是 `&[TaskState]`

切片只要求“一段连续、可读的状态”，所以 `Vec` 和固定数组都能传入：

```rust
let from_array = [TaskState::Pending];
let from_vec = vec![TaskState::Pending];

assert!(validate_history(&from_array).is_ok());
assert!(validate_history(&from_vec).is_ok());
```

状态历史长度为 \(k\) 时，本算法时间复杂度为 \(O(k)\)，额外空间复杂度为 \(O(1)\)。

---

## 9. 知识点六：区分全局错误和行级错误

### 完整示例：文件打开错误

创建 `src/inspector.rs`：

```rust
use std::io;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum InspectError {
    #[error("无法打开 {path}: {source}")]
    Open {
        path: String,
        #[source]
        source: io::Error,
    },

    // 下一空代码块在这里补全 Read 变体。
}
```

### 代码填空 06：补全读取错误与报告

填空前先统一类型：

- 所有行号和计数都使用 `usize`；
- `Read.source` 与完整示例 `Open.source` 一样，保留 `io::Error`；
- 状态计数的值是 `usize`；
- 行级错误数组的元素类型就是 `LineError`。

下面的空只重复这些类型，不引入新的方法。

参照 `Open`，在 `InspectError` 中补全 `Read`：

```rust
#[error("读取第 {line} 行时失败: {source}")]
Read {
    line: ____,
    #[source]
    source: ____,
},
```

继续补全报告：

```rust
use crate::model::TaskState;
use std::collections::HashMap;

#[derive(Debug)]
pub struct LineError {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub total_lines: usize,
    pub blank_lines: usize,
    pub valid_tasks: usize,
    pub state_counts: HashMap<TaskState, ____>,
    pub errors: Vec<____>,
}

impl Report {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}
```

### 关键知识：`Result<Report, InspectError>` 表示什么

它表示“文件能否完成检查”，不表示“所有任务是否合法”。

- 文件打不开或读取失败：返回 `Err(InspectError)`；
- 某行 JSON 损坏：向 `Report.errors` 添加记录，继续下一行；
- 所有行检查完成：返回 `Ok(Report)`，即使报告中存在坏行。

---

## 10. 知识点七：解析一行并查重

### 完整示例：解析与业务校验

```rust
let task: Task =
    serde_json::from_str(line).map_err(|error| format!("JSON 或字段校验失败：{error}"))?;

task.validate()?;
```

serde 检查 JSON 结构，`validate` 再检查业务规则。

### 代码填空 07：补全单行检查

填空前先明确：`String::clone()` 会创建一份独立字符串。例如 `task.id.clone()` 得到一份新的 ID，原来的 `task.id` 仍然有效。这里查重集合和返回的 `Task` 都需要持有 ID，因此使用这个写法。

函数最后的 `Ok(____)` 只需要装入已经解析并校验成功的局部变量 `task`。

```rust
use crate::model::Task;
use std::collections::HashSet;

fn inspect_line(line: &str, seen_ids: &mut HashSet<String>) -> Result<Task, String> {
    let task: Task =
        serde_json::from_str(line).map_err(|error| format!("JSON 或字段校验失败：{error}"))?;

    task.validate()?;

    // insert 返回 false，表示 ID 已存在。
    if !seen_ids.insert(task.id.____()) {
        return Err(format!("重复任务 ID：{}", task.id));
    }

    // 将任务所有权交给调用方。
    Ok(____)
}
```

### 关键知识：为什么需要 `&str` 和 `&mut HashSet`

- `&str`：只读取当前行，不移动调用方的 `String`；
- `&mut HashSet`：允许插入 ID，但集合仍由调用方持有；
- 函数返回后，调用方继续用同一个集合检查下一行。

这里的 `clone()` 有真实用途：`Task` 和查重集合需要分别持有一份 ID，不是为了绕过编译器。

---

## 11. 知识点八：逐行读取文件

### 完整示例：打开文件并创建读取器

```rust
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

pub fn inspect_file(path: &Path) -> Result<Report, InspectError> {
    let file = File::open(path).map_err(|source| InspectError::Open {
        path: path.display().to_string(),
        source,
    })?;

    let reader = BufReader::new(file);
    let mut seen_ids = HashSet::new();
    let mut report = Report::default();

    // 下一段代码从这里开始。
    Ok(report)
}
```

`BufReader::lines()` 每次产生一行，不需要一次性把整个文件载入内存。

### 代码填空 08：补全循环中的分支

填空前先明确：

- 空行数每次增加 `1`；
- Rust 使用 `continue` 跳过本次循环，直接进入下一行；
- `LineError.line` 保存当前循环已经定义的 `line_number`；
- 局部变量 `message` 与字段同名，可以使用 `message` 简写，不需要再写 `message: message`。

将下面循环放在 `Ok(report)` 之前：

```rust
for (index, line_result) in reader.lines().enumerate() {
    let line_number = index + 1;
    report.total_lines += 1;

    // 读取失败属于全局错误，直接结束文件检查。
    let line = line_result.map_err(|source| InspectError::Read {
        line: line_number,
        source,
    })?;

    if line.trim().is_empty() {
        report.blank_lines += ____;
        ____;
    }

    match inspect_line(&line, &mut seen_ids) {
        Ok(task) => {
            report.valid_tasks += 1;

            if let Some(state) = task.final_state() {
                *report.state_counts.entry(state).or_insert(0) += 1;
            }
        }
        Err(message) => {
            // 保存坏行信息，继续处理后续行。
            report.errors.push(LineError {
                line: ____,
                ____,
            });
        }
    }
}
```

### 关键知识：`Task` 的所有权在哪里

- `inspect_line` 返回 `Ok(task)`，把任务所有权交给 `inspect_file`；
- `task.final_state()` 通过 `&self` 临时借用任务；
- `Ok` 分支结束后，任务被释放；
- 报告只保存状态值和数量，不保存任务引用，因此没有悬垂引用。

---

## 12. 知识点九：解析命令行参数

### 完整示例：取得第一个参数

```rust
let path = args.next().ok_or_else(|| USAGE.to_string())?;
```

`next()` 返回 `Option<String>`；`ok_or_else` 把 `None` 转换为 `Err`；`?` 将错误返回给调用方。

### 代码填空 09：补全参数函数

在 `src/main.rs` 中加入：

```rust
mod inspector;
mod model;

use std::path::PathBuf;

fn parse_path(mut args: impl Iterator<Item = String>) -> Result<PathBuf, String> {
    const USAGE: &str = "用法：week01-task-inspector <tasks.jsonl>";

    let path = args.next().ok_or_else(|| USAGE.to_string())?;

    // 第一个路径之后还有参数，也属于用法错误。
    if args.next().is_some() {
        return Err(____.to_string());
    }

    Ok(PathBuf::from(____))
}
```

提示：错误信息复用常量，拥有所有权的路径由第一个参数构造。

### 关键知识：`impl Iterator<Item = String>`

它表示“任何能够产生 `String` 的迭代器”。函数只关心可以持续调用 `next()`，不需要知道具体迭代器类型。

---

## 13. 知识点十：把错误转换为退出码

### 完整示例：参数错误处理

```rust
let path = match parse_path(std::env::args().skip(1)) {
    Ok(path) => path,
    Err(message) => {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
};
```

`main` 返回 `ExitCode`，因此不能直接用 `?` 传播 `String` 或 `InspectError`，必须先转换。

### 代码填空 10：补全 `main`

本周退出码已经在下面统一定义，填空时直接使用：

| 退出码 | 含义 |
| --- | --- |
| `0` | 文件检查完成，没有坏行；代码中使用 `ExitCode::SUCCESS` |
| `1` | 参数错误、文件打开失败或读取失败 |
| `2` | 文件检查完成，但至少一行数据非法 |

```rust
use std::process::ExitCode;

fn main() -> ExitCode {
    let path = match parse_path(std::env::args().skip(1)) {
        Ok(path) => path,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    match inspector::inspect_file(&path) {
        Ok(report) => {
            print_report(&report);

            if report.is_valid() {
                ExitCode::SUCCESS
            } else {
                // 文件检查完成，但至少有一行数据非法。
                ExitCode::from(____)
            }
        }
        Err(error) => {
            eprintln!("错误：{error}");
            ExitCode::from(____)
        }
    }
}
```

### 代码填空 11：补全固定顺序的报告输出

```rust
use crate::model::TaskState;
use crate::inspector::Report;

fn print_report(report: &Report) {
    println!("检查完成");
    println!("总行数：{}", report.total_lines);
    println!("空行数：{}", report.blank_lines);
    println!("有效任务：{}", report.valid_tasks);
    println!("错误行数：{}", report.errors.len());

    for state in [
        TaskState::Pending,
        TaskState::Running,
        TaskState::____,
        TaskState::____,
    ] {
        let count = report.state_counts.get(&state).copied().unwrap_or(0);
        println!("{state}：{count}");
    }

    for error in &report.errors {
        eprintln!("第 {} 行：{}", error.line, error.message);
    }
}
```

提示：按照“待执行、执行中、成功、失败”的顺序补全。

### 关键知识：为什么固定状态输出顺序

直接遍历 `HashMap` 不保证展示顺序。使用固定数组后，每次运行都按相同顺序显示，便于阅读和自动化比较。

---

## 14. 使用教程提供的样例验收

创建 `examples/tasks.jsonl`，内容直接使用：

```jsonl
{"id":"task-001","kind":"echo","input":"hello rust","history":["pending","running","succeeded"]}
{"id":"task-002","kind":"wait","input":"10","history":["pending"]}
{"id":"task-003","kind":"fail","input":"模拟执行失败","history":["pending","running","failed"]}
```

创建 `examples/invalid-tasks.jsonl`，内容直接使用：

```jsonl
{"id":"task-001","kind":"echo","input":"valid","history":["pending"]}
{"id":"task-001","kind":"echo","input":"duplicate","history":["pending"]}
{"id":"task-003","kind":"wait","input":"abc","history":["pending"]}
{"id":"task-004","kind":"echo","input":"bad history","history":["pending","succeeded"]}
{"id":"task-005","kind":"unknown","input":"bad kind","history":["pending"]}
{"id":"task-006","kind":"echo","input":"bad json","history":["pending"]
```

执行：

```bash
cargo run -- examples/tasks.jsonl
cargo run -- examples/invalid-tasks.jsonl
```

正常文件预期统计：

```text
总行数：3
空行数：0
有效任务：3
错误行数：0
pending：1
running：0
succeeded：1
failed：1
```

异常文件只有第一行有效，其余五行依次触发：重复 ID、非法参数、非法状态转换、未知类型和 JSON 损坏。

---

## 15. 自动检查与本周验收

在项目根目录执行：

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
```

### 单元测试怎么跑

项目在 `src/model.rs` 和 `src/inspector.rs` 末尾自带了单元测试，不需要自己编写，也不要删除。完整运行：

```bash
cargo test
```

只运行某个文件的测试：

```bash
cargo test model::tests
cargo test inspector::tests
```

### 预期结果与目标

- `cargo fmt --check`：无输出，退出码为 0，表示格式符合 rustfmt；
- `cargo test`：显示 `running 17 tests`，最终输出 `test result: ok. 17 passed; 0 failed`，退出码为 0；
- `cargo test model::tests`：运行 11 项测试且全部通过；
- `cargo test inspector::tests`：运行 6 项测试且全部通过；
- `cargo clippy --all-targets -- -D warnings`：无警告，退出码为 0；
- 目标：先通过全部自动检查，再按第 14 节手动运行两份样例，确认报告内容和退出码正确。

### 代码完成度

- [ ] 所有 `____` 均已补全；
- [ ] 没有删除函数、字段或分支来绕过填空；
- [ ] 没有使用无意义的 `clone()` 或 `unwrap()` 消除错误；
- [ ] 没有删除项目自带的单元测试；
- [ ] 正常与异常样例均已实际运行。

### 关键知识

- [ ] 能解释枚举为什么比字符串更能约束状态；
- [ ] 能写出三条合法状态转换；
- [ ] 能解释 `&self`、`&str` 和 `&mut HashSet`；
- [ ] 能解释 `Option`、`Result` 和 `?`；
- [ ] 能说明 `Task` 从返回到释放的所有权流转；
- [ ] 能解释状态机校验的 \(O(k)\) 时间复杂度；
- [ ] 能区分全局错误和行级错误。

### 工程验收

- [ ] `cargo fmt --check` 通过；
- [ ] `cargo test` 通过全部 17 项单元测试；
- [ ] Clippy 严格检查通过；
- [ ] 合法文件退出码为 `0`；
- [ ] 参数或文件错误退出码为 `1`；
- [ ] 存在坏行时退出码为 `2`，且后续行仍被检查。

---

## 16. 最终交付物

```text
week01-task-inspector/
├── Cargo.toml
├── examples/
│   ├── tasks.jsonl
│   └── invalid-tasks.jsonl
└── src/
    ├── main.rs
    ├── model.rs
    └── inspector.rs
```

单元测试内联在 `model.rs` 和 `inspector.rs` 末尾，执行方式见第 15 节。

下一周将在 `Task` 中增加 `dependencies`，完成 **DAG 拓扑调度器**，让任务按照依赖关系生成真实执行顺序。
