# 第 02 周：DAG 拓扑调度器

> 本周目标：在第一周任务检查器的基础上增加任务依赖，保留所有合法任务，构建有向图，计算执行顺序，并检测未知依赖、自身依赖、重复依赖和循环依赖。

## 1. 本周要交付什么

项目名：`week02-dag-scheduler`

最终运行方式：

```bash
cargo run -- examples/dag-tasks.jsonl
```

合法输入示例：

```json
{"id":"fetch","kind":"echo","input":"获取素材","dependencies":[],"history":["pending"]}
{"id":"parse","kind":"echo","input":"解析素材","dependencies":["fetch"],"history":["pending"]}
```

第一周没有 `dependencies` 的旧文件仍然可以使用，因为该字段会有默认值 `[]`。

最终能力：

- 保存所有通过检查的任务；
- 把依赖关系转换成有向图；
- 拒绝自身依赖、未知依赖和重复依赖；
- 使用 Kahn 算法生成执行顺序；
- 检测循环依赖并报告仍未调度的任务；
- 多个任务同时可执行时，按照输入和入队顺序处理，保证输出稳定。

**本周学习主线：Vec 所有权保留 → HashMap 建图 → 入度 → 队列 → Kahn 拓扑排序。**

---

## 2. 本周练习规则

- 代码仍然按知识点拆成小段；
- 每个 `____` 所需的名称、规则或写法，都会在空位之前出现；
- 没介绍过的 API 不挖空；
- JSONL 样例和测试数据全部由教程给出；
- 人工只补全代码，不另外设计测试数据；
- 所有空位补全后再运行项目，不删除测试或错误分支绕过问题。

---

## 3. 复制第一周项目

确认第一周项目已经通过验收，然后复制项目目录。

Windows PowerShell：

```powershell
Copy-Item -Recurse week01-task-inspector week02-dag-scheduler
cd week02-dag-scheduler
```

修改 `Cargo.toml` 中的包名：

```toml
[package]
name = "week02-dag-scheduler"
version = "0.1.0"
edition = "2024"
```

依赖保持不变。

---

## 4. 知识点一：给任务增加依赖字段

### 完整示例：为反序列化字段提供默认值

Serde 可以使用字段类型的默认值：

```rust
#[serde(default)]
pub dependencies: Vec<String>
```

`Vec<String>` 的默认值是空数组，对应 JSON 的 `[]`。

### 代码填空 01：加入依赖字段

在 `src/model.rs` 的 `Task` 中，把下面字段放在 `kind` 和 `input` 之间：

```rust
// 没有 dependencies 字段时，使用 Vec 的默认值，也就是空数组。
#[serde(default)]
pub dependencies: Vec<____>,
```

依赖项保存的是其他任务的 ID。第一周已经明确：需要独立持有的任务 ID 使用 `String`。

第一周 `src/model.rs` 末尾的测试辅助函数 `make_task` 也直接构造 `Task`，需要同步加上 `dependencies: Vec::new(),`，否则 `cargo test` 会因为缺少字段而编译失败。

### 关键知识：为什么依赖使用 `Vec<String>`

- 一个任务可以依赖多个任务，所以使用 `Vec`；
- 每个元素是拥有所有权的任务 ID，所以使用 `String`；
- `Task` 返回后仍然独立存在，不依赖原始 JSON 行；
- `#[serde(default)]` 保证第一周旧输入继续有效。

---

## 5. 知识点二：检查完成后保留任务

第一周只统计任务，随后释放。第二周需要把合法任务交给拓扑调度器。

### 完整示例：向 Vec 移交所有权

```rust
let mut tasks = Vec::new();
let task = Task { /* 已有字段 */ };
tasks.push(task);
```

`push(task)` 将任务移动进 `Vec`。此后不能再次使用原变量 `task`，但可以通过 `tasks` 访问任务。

### 代码填空 02：给报告增加任务列表

在 `src/inspector.rs` 的 `Report` 中增加：

```rust
// 保存所有通过检查的任务，供后续建图使用。
pub tasks: Vec<____>,
```

这里保存的是第一周定义的完整任务类型。

### 代码填空 03：把合法任务保存进报告

将第一周 `inspect_file` 中的 `Ok(task)` 分支调整为：

```rust
Ok(task) => {
    report.valid_tasks += 1;

    if let Some(state) = task.final_state() {
        *report.state_counts.entry(state).or_insert(0) += 1;
    }

    // 统计完成后，再把任务移动进报告。
    report.tasks.push(____);
}
```

本空只需要填入刚刚完成统计、现在要移交给报告的局部变量。

### 关键知识：为什么 `push` 必须放在最后

`push(task)` 后，任务所有权已经移动。若后面再写 `task.final_state()`，编译器会报告使用了已经移动的值。

这里的所有权流转是：

```text
inspect_line 创建 Task
        ↓ 返回 Ok(task)
inspect_file 接收 Task
        ↓ push(task)
Report.tasks 持有 Task
        ↓ 返回 Report
main 借用 Report.tasks 建图
```

---

## 6. 知识点三：先确定图的含义

对依赖：

```text
parse 依赖 fetch
```

图中保存的边是：

```text
fetch -> parse
```

原因是：完成 `fetch` 后，需要找到并更新它的后继任务 `parse`。

本周使用两个哈希表：

```rust
use std::collections::HashMap;

// 每个任务当前还有多少个未完成的前置依赖。
let mut indegree: HashMap<&str, usize> = HashMap::new();

// 当前任务完成后，需要通知哪些后继任务。
let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
```

例如：

```text
indegree["parse"] = 1
dependents["fetch"] = ["parse"]
```

### 关键知识：为什么可以暂存 `&str`

这些引用只存在于 `topological_order(&[Task])` 执行期间，指向调用方提供的任务切片。

函数不会把引用返回给外部，最终返回的是拥有所有权的 `Vec<String>`。因此不需要为了让图独立存在而复制所有 ID。

---

## 7. 知识点四：定义图错误

创建 `src/graph.rs`，先引入：

```rust
use crate::model::Task;
use std::collections::{HashMap, HashSet, VecDeque};
use thiserror::Error;
```

### 完整示例：未知依赖错误

```rust
#[derive(Debug, Error)]
pub enum GraphError {
    #[error("任务 {id} 重复出现")]
    DuplicateTask { id: String },

    #[error("任务 {id} 依赖了不存在的任务 {dependency}")]
    UnknownDependency { id: String, dependency: String },

    // 后续变体在这里加入。
}
```

### 代码填空 04：补全其他图错误

在 `GraphError` 中继续加入：

```rust
#[error("任务 {id} 不能依赖自身")]
SelfDependency { id: ____ },

#[error("任务 {id} 重复依赖 {dependency}")]
DuplicateDependency { id: String, dependency: ____ },

#[error("检测到循环依赖，剩余任务：{remaining:?}")]
Cycle { remaining: Vec<____> },
```

填空所需的类型前面都已经出现：

- 任务 ID 使用 `String`；
- 依赖 ID 与任务 ID 类型相同；
- 剩余任务是多个任务 ID。

---

## 8. 知识点五：登记所有任务并生成入度

在 `src/graph.rs` 中开始编写：

```rust
pub fn topological_order(tasks: &[Task]) -> Result<Vec<String>, GraphError> {
    let mut indegree: HashMap<&str, usize> = HashMap::new();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();

    // 后续代码在这里依次加入。
}
```

### 完整示例：登记一个任务

```rust
let id = task.id.as_str();

if indegree.insert(id, 0).is_some() {
    return Err(GraphError::DuplicateTask { id: id.to_string() });
}

dependents.insert(id, Vec::new());
```

- `as_str()` 借用任务中的 ID；
- 第一次 `insert` 返回 `None`；
- 再次插入相同 ID 会返回旧值，因此能识别重复任务；
- 每个任务的初始入度为 `0`。

### 代码填空 05：登记任务切片

把下面循环加入 `topological_order`：

```rust
for task in tasks {
    let id = task.id.as_str();

    if indegree.insert(id, 0).is_some() {
        return Err(GraphError::DuplicateTask { id: id.to_string() });
    }

    dependents.insert(____, Vec::new());
}
```

本空填入刚刚从当前任务取得、同时用于两个哈希表的局部变量。

---

## 9. 知识点六：检查依赖并建立边

### 完整示例：自身依赖与未知依赖

```rust
if dependency.as_str() == task.id.as_str() {
    return Err(GraphError::SelfDependency {
        id: task.id.clone(),
    });
}

if !indegree.contains_key(dependency.as_str()) {
    return Err(GraphError::UnknownDependency {
        id: task.id.clone(),
        dependency: dependency.clone(),
    });
}
```

这里只在构造错误时复制 ID；正常建图仍然使用借用。

### 代码填空 06：补全重复依赖检查

`HashSet::insert` 第一周已经使用：首次插入返回 `true`，重复插入返回 `false`。

继续加入：

```rust
for task in tasks {
    // 每个任务使用独立集合，只检查它自己的依赖列表。
    let mut seen_dependencies = HashSet::new();

    for dependency in &task.dependencies {
        if dependency.as_str() == task.id.as_str() {
            return Err(GraphError::SelfDependency {
                id: task.id.clone(),
            });
        }

        if !indegree.contains_key(dependency.as_str()) {
            return Err(GraphError::UnknownDependency {
                id: task.id.clone(),
                dependency: dependency.clone(),
            });
        }

        if !seen_dependencies.____(dependency.as_str()) {
            return Err(GraphError::DuplicateDependency {
                id: task.id.clone(),
                dependency: dependency.clone(),
            });
        }

        // 下一段在这里建立依赖边。
    }
}
```

本空使用第一周查重时相同的集合修改方法。

### 代码填空 07：更新入度和后继列表

已经确定：边从 `dependency` 指向当前 `task`。

因此：

- 当前任务多了一个前置依赖，入度增加 `1`；
- 当前任务 ID 要加入 `dependency` 的后继列表。

继续补全：

```rust
// entry 找到当前任务的入度，or_insert(0) 提供默认值。
*indegree.entry(task.id.as_str()).or_insert(0) += ____;

// 建立 dependency -> task 的边。
dependents
    .entry(dependency.as_str())
    .or_default()
    .push(task.id.____());
```

最后一空使用前面登记任务时相同的字符串借用方法。

---

## 10. 知识点七：把入度为零的任务放入队列

### 完整示例：VecDeque 的两端操作

```rust
let mut ready = VecDeque::new();
ready.push_back("fetch");       // 从队尾加入
let next = ready.pop_front();  // 从队头取出，返回 Option<&str>
```

`pop_front()` 在队列非空时返回 `Some(id)`，为空时返回 `None`。

### 代码填空 08：建立初始可执行队列

继续加入：

```rust
let mut ready = VecDeque::new();

for task in tasks {
    let degree = indegree.get(task.id.as_str()).copied().unwrap_or(0);

    if degree == 0 {
        ready.push_back(task.id.____());
    }
}

let mut order = Vec::with_capacity(tasks.len());
```

本空仍然使用 `Task.id` 的字符串借用方法。

### 关键知识：为什么按任务切片建立初始队列

直接遍历 `HashMap` 的顺序不稳定。这里按照输入任务顺序检查入度，因此同时可执行的任务会按输入顺序入队，运行结果可以复现。

---

## 11. 知识点八：执行 Kahn 拓扑排序

算法循环不变量：

1. `ready` 中所有任务的当前入度都为零；
2. `order` 中任务的前置依赖已经全部处理；
3. 每次取出一个任务，只会减少其后继任务的入度；
4. 后继入度降为零时，才可以进入 `ready`。

### 完整示例：取出任务并记录顺序

```rust
while let Some(id) = ready.pop_front() {
    // id 是 &str；to_string 创建由返回值拥有的任务 ID。
    order.push(id.to_string());
}
```

队列变空时，`while let` 自动结束。

### 代码填空 09：处理后继任务

将完整循环补全为：

```rust
while let Some(id) = ready.____() {
    order.push(id.to_string());

    if let Some(children) = dependents.get(id) {
        for &child in children {
            // 图构建阶段已经登记所有任务，缺失表示内部实现错误。
            let degree = indegree.get_mut(child).expect("建图时已登记所有任务");

            *degree -= ____;

            if *degree == ____ {
                ready.push_back(child);
            }
        }
    }
}
```

填空前明确：

- 从队头取出任务的方法刚刚给出；
- 每处理一个前置任务，后继入度减少 `1`；
- 入度为 `0` 时，后继才进入队列。

### 关键知识：为什么不会重复加入普通任务

一个任务只有在入度从零以上降到零的那一次才会入队。入度已经是零后不会继续处理同一条依赖边，因为每条边只被处理一次。

---

## 12. 知识点九：识别循环依赖

### 完整示例：比较完成数量

```rust
if order.len() != tasks.len() {
    // 有任务没有进入执行顺序。
}
```

如果图中无环，所有任务最终都能进入 `order`。若仍有任务入度大于零，它们位于环上，或依赖环上的任务。

### 代码填空 10：返回循环错误

在函数最后加入：

```rust
if order.len() != tasks.len() {
    let remaining = tasks
        .iter()
        .filter(|task| indegree.get(task.id.as_str()).copied().unwrap_or(0) > 0)
        .map(|task| task.id.clone())
        .collect();

    return Err(GraphError::____ { remaining });
}

Ok(order)
```

本空使用前面定义的、包含 `remaining` 字段的图错误变体。

### 关键知识：剩余任务不一定全部直接位于环上

例如：

```text
a -> b -> a
c 依赖 a
```

`c` 本身不在环中，但因为依赖永远无法完成，它的入度也不会降为零。因此错误报告使用“剩余任务”，不声称它们全部是环节点。

---

## 13. 知识点十：在主程序中调用调度器

在 `src/main.rs` 中声明：

```rust
mod graph;
```

同时把 `parse_path` 中 `USAGE` 的程序名从 `week01-task-inspector` 改为 `week02-dag-scheduler`。

本周退出码统一为：

| 退出码 | 含义 |
| --- | --- |
| `0` | 检查通过并成功生成执行顺序 |
| `1` | 参数、文件打开或文件读取错误 |
| `2` | 存在行级数据错误 |
| `3` | 图结构错误 |

### 完整示例：有行级错误时不建图

```rust
if !report.is_valid() {
    print_report(&report);
    return ExitCode::from(2);
}
```

即使部分任务合法，也不对残缺输入生成执行顺序。

这两段代码合起来替换第一周 `main` 中 `Ok(report)` 分支的内容；没有行级错误时不再调用 `print_report`，成功路径只输出执行顺序。

### 代码填空 11：输出执行顺序

在文件检查成功且没有行级错误后调用：

```rust
match graph::topological_order(&report.tasks) {
    Ok(order) => {
        println!("执行顺序：");

        for (index, id) in order.iter().enumerate() {
            println!("{}. {}", index + 1, id);
        }

        ExitCode::SUCCESS
    }
    Err(error) => {
        eprintln!("调度失败：{error}");
        ExitCode::from(____)
    }
}
```

本空使用上方表格中“图结构错误”的退出码。

---

## 14. 使用教程提供的完整样例

创建 `examples/dag-tasks.jsonl`：

```jsonl
{"id":"fetch","kind":"echo","input":"获取素材","dependencies":[],"history":["pending"]}
{"id":"parse","kind":"echo","input":"解析素材","dependencies":["fetch"],"history":["pending"]}
{"id":"render","kind":"wait","input":"10","dependencies":["parse"],"history":["pending"]}
{"id":"audit","kind":"echo","input":"检查素材","dependencies":["fetch"],"history":["pending"]}
```

执行：

```bash
cargo run -- examples/dag-tasks.jsonl
```

预期执行顺序：

```text
1. fetch
2. parse
3. audit
4. render
```

`fetch` 完成后，`parse` 先入队，`audit` 随后入队；`parse` 完成后，`render` 排在 `audit` 后面。

### 循环依赖样例

创建 `examples/cycle-tasks.jsonl`：

```jsonl
{"id":"a","kind":"echo","input":"A","dependencies":["c"],"history":["pending"]}
{"id":"b","kind":"echo","input":"B","dependencies":["a"],"history":["pending"]}
{"id":"c","kind":"echo","input":"C","dependencies":["b"],"history":["pending"]}
```

执行：

```bash
cargo run -- examples/cycle-tasks.jsonl
```

预期：程序返回图错误，列出 `a`、`b`、`c`，退出码为 `3`。

### 未知依赖样例

创建 `examples/unknown-dependency.jsonl`：

```jsonl
{"id":"render","kind":"echo","input":"渲染","dependencies":["missing"],"history":["pending"]}
```

预期：报告 `render` 依赖了不存在的 `missing`，退出码为 `3`。

### 自身依赖样例

创建 `examples/self-dependency.jsonl`：

```jsonl
{"id":"render","kind":"echo","input":"渲染","dependencies":["render"],"history":["pending"]}
```

预期：报告任务不能依赖自身，退出码为 `3`。

### 重复依赖样例

创建 `examples/duplicate-dependency.jsonl`：

```jsonl
{"id":"fetch","kind":"echo","input":"获取","dependencies":[],"history":["pending"]}
{"id":"render","kind":"echo","input":"渲染","dependencies":["fetch","fetch"],"history":["pending"]}
```

预期：报告 `render` 重复依赖 `fetch`，退出码为 `3`。

---

## 15. 使用单元测试验证算法

项目在 `src/graph.rs` 末尾自带 6 项单元测试，不需要自己编写，也不要删除。

运行全部测试：

```bash
cargo test
```

只运行图算法测试：

```bash
cargo test graph::tests
```

### 预期结果

- `cargo test`：显示 `running 23 tests`，最终输出 `test result: ok. 23 passed; 0 failed`（包含第一周 17 项和本周 6 项）；
- `cargo test graph::tests`：显示 `running 6 tests`，最终输出 `test result: ok. 6 passed; 0 failed`；
- 6 项测试分别验证：稳定依赖顺序、循环依赖、未知依赖、自身依赖、重复依赖、空任务列表。

### 测试的目的和作用

- 用固定输入锁定 Kahn 实现的正确行为：合法 DAG 必须得到稳定顺序，各类非法图必须返回对应的 `GraphError`；
- 保护后续重构：后续章节改动任务模型和存储层时，这组测试可以快速发现调度算法被破坏；
- 覆盖边界与异常路径：空任务列表、环、未知依赖、自身依赖和重复依赖，不依赖手动构造 JSONL 也能验证。

---

## 16. 算法记录与复杂度

### 输入

一组任务 `&[Task]`，每个任务包含唯一 ID 和依赖 ID 列表。

### 输出

- 成功：拥有所有权的任务 ID 执行顺序 `Vec<String>`；
- 失败：明确的 `GraphError`。

### 核心不变量

- 每个任务初始入度等于依赖数量；
- 每条依赖边只处理一次；
- 只有入度为零的任务才会进入就绪队列；
- 进入 `order` 的任务，其所有前置依赖已经处理；
- 若最终数量不足，则存在循环或依赖循环的任务。

### 复杂度

设任务数为 \(V\)，有效依赖边数为 \(E\)：

- 建图时间：平均 \(O(V+E)\)；
- 队列处理时间：平均 \(O(V+E)\)；
- 总时间复杂度：平均 \(O(V+E)\)；
- 图、入度、队列和结果存储空间：\(O(V+E)\)。

哈希表存在最坏情况退化，本课程按正常哈希分布使用平均复杂度描述。

---

## 17. 本周验收清单

### 代码与功能

- [ ] 所有 `____` 均已补全；
- [ ] 第一周没有 `dependencies` 的旧 JSONL 仍可读取；
- [ ] 合法任务被保存在 `Report.tasks` 中；
- [ ] 自身、未知和重复依赖分别返回明确错误；
- [ ] 合法 DAG 能生成稳定执行顺序；
- [ ] 循环依赖不会导致死循环；
- [ ] 行级错误存在时不进行调度；
- [ ] 图错误使用退出码 `3`。

### 所有权与数据结构

- [ ] 能解释 `report.tasks.push(task)` 后为什么不能继续使用原变量；
- [ ] 能解释图中 `&str` 指向哪里、为什么不会悬垂；
- [ ] 能解释为什么最终返回 `Vec<String>` 而不是 `Vec<&str>`；
- [ ] 能解释 `dependents` 中为什么保存“后继任务”；
- [ ] 能解释入度为什么会在执行过程中变化。

### 算法与工程

- [ ] 能写出 Kahn 算法的四条循环不变量；
- [ ] 能推导平均 \(O(V+E)\) 时间复杂度；
- [ ] 项目自带的 `graph` 六项单元测试全部通过；
- [ ] 第一周样例和单元测试继续通过；
- [ ] `cargo fmt --check` 通过；
- [ ] `cargo clippy --all-targets -- -D warnings` 通过；
- [ ] 正常、循环、未知、自身和重复依赖样例均已运行。

---

## 18. 最终交付物

```text
week02-dag-scheduler/
├── Cargo.toml
├── examples/
│   ├── dag-tasks.jsonl
│   ├── cycle-tasks.jsonl
│   ├── unknown-dependency.jsonl
│   ├── self-dependency.jsonl
│   ├── duplicate-dependency.jsonl
│   ├── tasks.jsonl
│   └── invalid-tasks.jsonl
└── src/
    ├── main.rs
    ├── model.rs
    ├── inspector.rs
    └── graph.rs
```

下一周将把任务存储抽象为统一接口，完成 **泛型任务仓库**，让内存存储和持久化存储可以替换，而不修改任务领域逻辑。
