# 第 04 周：带 LRU 缓存的任务查询器

> 本周目标：在第三周任务仓库外增加一个通用缓存查询层，手工实现 LRU 淘汰顺序，观察命中、未命中和淘汰，并保证更新、删除后不会读到旧缓存。

## 1. 本周要交付什么

项目名：`week04-lru-query`

最终运行方式：

```bash
# 在内存仓库前增加 LRU 缓存
cargo run -- memory

# 在 JSONL 持久化仓库前增加 LRU 缓存
cargo run -- jsonl examples/store.jsonl
```

最终能力：

- 使用容量有限的 LRU 缓存保存任务；
- 查询命中时更新任务的最近使用顺序；
- 容量不足时淘汰最久未使用的任务；
- 记录命中、未命中和淘汰次数；
- 同一个缓存查询层可以包装内存仓库和 JSONL 仓库；
- 新增、更新、删除后同步维护缓存；
- 容量为 0 时安全退化为直接查询仓库；
- 使用教程提供的固定查询序列复现结果。

**本周学习主线：缓存语义 → LRU 顺序 → `HashMap + VecDeque` → 泛型缓存层 → 所有权边界 → 写后一致性。**

---

## 2. 先理解：缓存不是另一个数据源

第三周的仓库负责保存真实任务。本周缓存只保存其中一部分副本，用来减少重复查询。

这里必须明确谁是权威数据：

```text
TaskStore：权威数据，决定任务真实状态
LruCache：临时副本，只允许加速查询，不决定业务事实
```

因此缓存可以清空、可以淘汰、可以在重启后消失，但不能在底层更新后继续提供旧值。

### 三个核心术语

- **命中（hit）**：缓存中存在目标任务，直接返回；
- **未命中（miss）**：缓存中没有，需要查询底层仓库；
- **淘汰（eviction）**：缓存已满，加入新任务前移除一个旧任务。

### 为什么是 LRU，而不是简单 FIFO

FIFO 只关心“谁最早进入缓存”。LRU 关心“谁最久没有被使用”。

假设容量为 2：

```text
放入 alpha：alpha
放入 beta： alpha → beta
查询 alpha：beta  → alpha
```

虽然 alpha 更早进入，但它刚刚被使用，所以 beta 变成最久未使用项。此时放入 gamma，应淘汰 beta：

```text
淘汰 beta 后：alpha
放入 gamma： alpha → gamma
```

**命中会改变淘汰顺序，这是 LRU 与普通先进先出缓存的关键区别。**

---

## 3. 本周练习规则

- 代码按知识点拆分，不一次展示完整文件；
- 每个 `____` 所需名称、类型或 API 都先在附近出现；
- 未介绍过的语法不挖空；
- 测试数据、查询顺序和预期统计由教程提供；
- 不通过增加无意义 `clone()` 绕过借用问题；
- 不删除命中、淘汰或一致性测试来让项目通过；
- 所有代码只写入教程，不要求另外生成测试数据文件。

---

## 4. 复制第三周项目

确认第三周项目已通过验收，然后复制：

```powershell
Copy-Item -Recurse week03-task-store week04-lru-query
cd week04-lru-query
```

修改包名：

```toml
[package]
name = "week04-lru-query"
version = "0.1.0"
edition = "2024"
```

本周不增加新的运行时依赖，只使用标准库和第三周已有代码。

新增：

```text
src/cache.rs
```

第三周的 `model.rs` 和 `store.rs` 保持不变。本周不会为了缓存去破坏已有仓库接口。

---

## 5. 知识点一：设计 LRU 的数据结构

### 先理解：为什么需要两个结构配合

如果只用 `HashMap<String, Task>`，可以按 ID 快速找到任务，却不知道哪个任务最久未使用。

如果只用 `VecDeque<String>`，可以维护先后顺序，却还要另外寻找任务内容。

本周组合二者：

```rust
use std::collections::{HashMap, VecDeque};
```

```text
HashMap<String, Task>
    负责按 ID 找到任务

VecDeque<String>
    队头：最久未使用
    队尾：最近使用
```

两个结构保存相同的任务 ID 集合，但职责不同。Map 不负责顺序，Deque 不负责任务内容。

### 本周有意选择的简单实现

查询命中时，需要从 VecDeque 中找到该 ID，将它移到队尾。因此本周 LRU 的顺序更新为 \(O(k)\)，其中 \(k\) 是缓存容量。

生产级 O(1) LRU 通常需要“哈希表 + 双向链表”或现成库。现在先选择无 unsafe、易观察、容易测试的实现，重点验证算法语义，而不是过早优化。

### 完整示例：统计结构

创建 `src/cache.rs`，加入：

```rust
use crate::model::Task;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}
```

计数器用于回答“缓存是否真的被使用”，不能靠感觉判断优化是否有效。

### 代码填空 01：建立缓存结构

```rust
pub struct LruCache {
    capacity: usize,
    tasks: HashMap<String, Task>,
    order: VecDeque<____>,
    stats: CacheStats,
}

impl LruCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            tasks: HashMap::new(),
            order: VecDeque::new(),
            stats: CacheStats::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }
}
```

`order` 中只保存任务 ID，所以本空使用与 Map 键一致的拥有字符串类型。

本周命令行演示只调用 `new`、`len`、`stats`、`get`、`put`；`is_empty` 以及后文的 `invalidate`、`CachedTaskStore::insert`、`update`、`remove` 由测试覆盖。为保留完整接口并通过严格 Clippy，这些方法都标注 `#[allow(dead_code)]`。

### 必须始终成立的不变量

1. `tasks.len() == order.len()`；
2. `order` 中不能有重复 ID；
3. Map 中每个 ID 必须在 Deque 中出现一次；
4. Deque 中每个 ID 必须能在 Map 中找到；
5. 队头永远是最久未使用项，队尾永远是最近使用项；
6. `tasks.len() <= capacity`。

后续每个方法都在维护这些条件，而不是只让编译通过。

---

## 6. 知识点二：把任务提升为最近使用

### 先理解：为什么读取也需要 `&mut self`

普通仓库查询只读取数据，可以使用 `&self`。LRU 查询命中后还要做两件事：

1. 修改该 ID 在 `order` 中的位置；
2. 增加命中计数。

所以缓存的 `get` 必须使用 `&mut self`。这里的变化不代表业务任务被修改，而是缓存自身的元数据发生变化。

### 完整示例：查找位置并移除元素

```rust
let mut order = VecDeque::from(["alpha".to_string(), "beta".to_string()]);

if let Some(position) = order.iter().position(|id| id == "alpha") {
    let _ = order.remove(position);
}

order.push_back("alpha".to_string());
```

执行后顺序为 `beta → alpha`。

- `position` 返回第一个匹配元素的下标；
- `remove(position)` 删除该位置的元素；
- `push_back` 把它放到最近使用端。

### 代码填空 02：实现 `touch`

继续在 `impl LruCache` 中加入：

```rust
fn touch(&mut self, id: &str) {
    if let Some(position) = self.order.iter().position(|cached_id| cached_id == id) {
        let _ = self.order.____(position);
    }

    self.order.push_back(id.to_string());
}
```

本空使用刚刚展示的“按下标移除元素”方法。

### 为什么先移除再加入

如果直接 `push_back`，同一个 ID 会同时出现在两个位置，破坏不变量。以后淘汰时可能只删除其中一个 ID，留下重复记录。

`touch` 是私有方法，调用者不能随意修改顺序；只有缓存内部的命中和更新逻辑可以调用它。

---

## 7. 知识点三：实现缓存查询

### 完整查询流程

```text
收到 ID
  ├─ Map 中不存在
  │    ├─ misses + 1
  │    └─ 返回 None，由外层查询仓库
  │
  └─ Map 中存在
       ├─ touch(id)
       ├─ hits + 1
       └─ 返回 &Task
```

缓存本身不知道 JSONL 或内存仓库，也不应该在未命中时偷偷访问文件。它只回答“我有没有这个任务”，由外层决定下一步。

### 代码填空 03：区分命中与未命中

继续在 `impl LruCache` 中加入：

```rust
pub fn get(&mut self, id: &str) -> Option<&Task> {
    if !self.tasks.contains_key(id) {
        self.stats.____ += 1;
        return None;
    }

    self.touch(id);
    self.stats.____ += 1;
    self.tasks.get(id)
}
```

两个空分别使用 `CacheStats` 中已经定义的“未命中”和“命中”字段。

### 为什么最后还能返回 `&Task`

`touch` 只修改 `order`，不会删除或替换 Map 中的任务。完成顺序更新后，再借用 Map 中的值并返回。

返回引用意味着这次命中没有复制任务内容。外层如果需要拥有任务，可以在明确位置调用 `.clone()`，后面会解释为什么缓存查询层最终选择返回拥有所有权的任务。

### 未找到也计数

缓存未命中不等于系统错误。`None` 只说明缓存里没有，底层仓库仍可能找到任务。真正的仓库错误由外层 `Result` 表达。

---

## 8. 知识点四：实现新增、覆盖与淘汰

### 先理解：`put` 有两种不同路径

**路径 A：任务已经在缓存中。**

这是更新已有值，不应增加缓存长度，也不能直接淘汰其他任务。更新后调用 `touch`，让它成为最近使用项。

**路径 B：任务不在缓存中。**

如果缓存已满，先移除队头 ID，再从 Map 删除对应任务；然后加入新任务。容量为 0 时直接不保存。

### 完整示例：淘汰队头

```rust
if let Some(oldest) = self.order.pop_front() {
    let previous = self.tasks.remove(&oldest);
    debug_assert!(previous.is_some());
    self.stats.evictions += 1;
}
```

`pop_front` 取出最久未使用 ID。只有真正移除了一个已有任务，才增加淘汰计数。`debug_assert!(previous.is_some())` 在调试构建中检查 Map 确实包含该 ID，用于尽早暴露两个结构不同步的内部错误。

### 代码填空 04：补全 `put`

继续在 `impl LruCache` 中加入：

```rust
pub fn put(&mut self, task: Task) {
    if self.capacity == 0 {
        return;
    }

    let id = task.id.clone();

    if self.tasks.contains_key(&id) {
        let _ = self.tasks.insert(id.clone(), task);
        self.____(&id);
        return;
    }

    if self.tasks.len() == self.capacity {
        let oldest = self
            .order
            .pop_front()
            .expect("非空 LRU 必须存在最久未使用键");

        let previous = self.tasks.remove(&oldest);
        debug_assert!(previous.is_some());
        self.stats.evictions += 1;
    }

    self.order.push_back(id.clone());
    let _ = self.tasks.insert(id, task);
}
```

本空使用刚刚实现的“把已有任务提升为最近使用”的方法。

### 为什么先保存 `id`

`task` 最终会被移动进 Map，移动后不能再读取 `task.id`。提前复制 ID 有两个真实用途：

- 更新或维护 `order`；
- 作为 Map 的键。

这与前一周相同：复制有明确用途，不是为了逃避所有权错误。

### 为什么使用 `expect`

当 `tasks.len() == capacity` 且容量大于 0 时，不变量保证 `order` 非空。如果这里仍然取不到队头，说明缓存内部状态已经损坏，继续运行只会掩盖实现错误。

`expect` 不用于处理正常业务失败，而是标记“理论上不应发生”的内部不变量破坏。

---

## 9. 知识点五：删除缓存项

### 先理解：只删 Map 或只删 Deque 都不行

如果只删 Map，Deque 会留下无效 ID，未来淘汰时找不到对应任务；如果只删 Deque，Map 仍能命中旧任务。

因此删除必须同时维护两个结构，并再次保持二者同步。

### 代码填空 05：实现 `invalidate`

继续在 `impl LruCache` 中加入：

```rust
#[allow(dead_code)]
pub fn invalidate(&mut self, id: &str) {
    if self.tasks.remove(id).is_some() {
        let position = self
            .order
            .iter()
            .position(|cached_id| cached_id == id)
            .expect("Map 中的键必须在顺序队列中出现一次");

        let _ = self.order.____(position);
    }
}
```

本空与 `touch` 中“删除旧位置”使用同一个 VecDeque 方法。

### 为什么不统计为淘汰

`evictions` 专指容量压力导致的被动淘汰。业务删除、主动失效属于另一件事，混入该指标会让容量分析失真。

---

## 10. 知识点六：设计通用缓存查询层

### 先理解：为什么不直接让缓存实现第三周的 `TaskStore`

第三周的接口是：

```rust
fn get(&self, id: &str) -> Result<Option<&Task>, StoreError>;
```

本周缓存查询需要修改使用顺序和统计，因此需要 `&mut self`；同时，一次查询可能先从缓存返回值，也可能在未命中后修改缓存再返回值，最终选择返回独立的 `Task`。

如果硬把新逻辑塞回旧签名，就不得不引入内部可变性或处理无法安全返回的引用。本周先保持问题清晰：新增 `CachedTaskStore<S>` 查询层，不宣称它与旧接口完全相同。

### 泛型包装的意义

```rust
CachedTaskStore<MemoryTaskStore>
CachedTaskStore<JsonlTaskStore>
```

它们共享同一套缓存逻辑，但底层仓库不同。`S: TaskStore` 给出最低能力要求，缓存层不需要知道路径、文件或持久化细节。

### 完整示例：定义泛型缓存层

继续在 `src/cache.rs` 中加入：

```rust
use crate::store::{StoreError, TaskStore};

pub struct CachedTaskStore<S> {
    store: S,
    cache: LruCache,
}

impl<S: TaskStore> CachedTaskStore<S> {
    pub fn new(store: S, capacity: usize) -> Self {
        Self {
            store,
            cache: LruCache::new(capacity),
        }
    }

    pub fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }
}
```

`store: S` 表示缓存层取得底层仓库所有权。外部不能绕过缓存随意修改这个仓库，一致性更容易维护。

### 完整示例：命中分支

```rust
if let Some(task) = self.cache.get(id) {
    return Ok(Some(task.clone()));
}
```

这里从缓存借到 `&Task`，然后复制成独立任务返回。返回后，后续查询可以再次修改缓存顺序，不会与上一次返回值产生借用冲突。

### 代码填空 06：实现缓存优先查询

继续在同一个 `impl<S: TaskStore>` 中加入：

```rust
pub fn get(&mut self, id: &str) -> Result<Option<Task>, StoreError> {
    if let Some(task) = self.cache.get(id) {
        return Ok(Some(task.____()));
    }

    let task = match self.store.get(id)? {
        Some(task) => task.clone(),
        None => return Ok(None),
    };

    // 缓存一份，调用方持有一份，两者互不借用。
    self.cache.put(task.clone());
    Ok(Some(task))
}
```

本空重复上方命中分支的方法：把借来的 `&Task` 复制为独立的 `Task`。其余未命中流程作为写操作前的完整参照。

### 为什么这里复制两次，但不属于滥用

未命中后需要两个独立副本：

1. 一个保存在缓存中；
2. 一个返回给调用方。

任务包含 String 和 Vec，因此复制有真实成本。本周优先把所有权边界讲清楚；第 5 周学习 `Arc` 后，可以再评估共享只读任务是否能减少复制，但也会引入新的并发与可变性约束。

### 为什么不缓存“任务不存在”

本周围到 `None` 直接返回，不写入缓存。这样后续新增同 ID 任务时，不会被旧的“不存在”结果挡住。

负缓存可以用于防止恶意重复查询，但必须设计过期和新增失效规则，不属于本周范围。

---

## 11. 知识点七：保证写入后的缓存一致性

### 先理解：写通过，而不是先改缓存

本周策略是：

```text
先成功写入底层仓库
→ 再更新或删除缓存
→ 任一步失败都把错误返回
```

底层仓库始终是权威数据。若底层写入失败，就不修改缓存，避免缓存展示一个实际上没有保存的状态。

### 完整示例：新增后同步缓存

```rust
#[allow(dead_code)]
pub fn insert(&mut self, task: Task) -> Result<(), StoreError> {
    self.store.insert(task.clone())?;
    self.cache.put(task);
    Ok(())
}
```

新增成功后，直接把新任务放入缓存。下一次查询可以立即命中。

### 代码填空 07：更新后替换旧缓存

继续在同一个 `impl<S: TaskStore>` 中加入：

```rust
#[allow(dead_code)]
pub fn update(&mut self, task: Task) -> Result<(), StoreError> {
    self.store.update(task.clone())?;
    self.cache.____(task);
    Ok(())
}
```

本空使用“插入新任务或覆盖已有任务并维护 LRU 顺序”的方法。

### 代码填空 08：删除后使缓存失效

继续加入：

```rust
#[allow(dead_code)]
pub fn remove(&mut self, id: &str) -> Result<Task, StoreError> {
    let removed = self.store.remove(id)?;
    self.cache.____(id);
    Ok(removed)
}
```

本空使用“同时从 Map 和顺序队列删除指定 ID”的方法。

### 为什么更新用 `put`，删除用 `invalidate`

- 更新后任务仍存在，缓存应该保存新版本；
- 删除后任务不存在，缓存不能再返回任何版本；
- 两者都先等待底层操作成功；
- 如果更新或删除失败，缓存保持原状，与原仓库状态一致。

### 本周暂不缓存分页结果

分页结果涉及一组任务以及游标。任何一个任务变化，都可能影响多个页面。若现在缓存分页，就会使失效规则迅速复杂化。

本周只缓存按 ID 查询，分页仍直接访问仓库。这是一个有意的范围控制，而不是功能遗漏。

---

## 12. 使用固定查询序列观察 LRU

### 查询顺序

教程统一使用：

```text
alpha → alpha → beta → gamma → beta → alpha
```

缓存容量固定为 2。

| 步骤 | 查询 | 结果 | 操作后的顺序（旧 → 新） | 淘汰 |
|---|---|---|---|---|
| 1 | alpha | miss | alpha | 无 |
| 2 | alpha | hit | alpha | 无 |
| 3 | beta | miss | alpha → beta | 无 |
| 4 | gamma | miss | beta → gamma | alpha |
| 5 | beta | hit | gamma → beta | 无 |
| 6 | alpha | miss | beta → alpha | gamma |

最终统计：

```text
hits = 2
misses = 4
evictions = 2
```

这个序列同时验证：重复命中、容量限制、命中改变顺序，以及淘汰后重新加载。

---

## 13. 编写演示入口

### 完整示例：固定任务数据

在 `src/main.rs` 中声明模块并加入：

```rust
mod cache;
mod model;
// 本周演示不再读取分页结果 TaskPage，避免修改第三周 store.rs。
#[allow(dead_code)]
mod store;

use crate::model::{Task, TaskKind, TaskState};
use crate::store::StoreError;

fn sample_tasks() -> Vec<Task> {
    ["alpha", "beta", "gamma"]
        .into_iter()
        .map(|id| Task {
            id: id.to_string(),
            kind: TaskKind::Echo,
            dependencies: Vec::new(),
            input: format!("task {id}"),
            history: vec![TaskState::Pending],
        })
        .collect()
}
```

`mod store;` 上的 `#[allow(dead_code)]` 用来抑制第三周分页字段 `TaskPage::{items, next_cursor}` 在命令行目标中的 `dead_code` 告警；这样无需改动第三周的 `store.rs`。

### 完整示例：为仓库准备数据

```rust
use crate::store::TaskStore;

fn seed<S: TaskStore>(store: &mut S) -> Result<(), StoreError> {
    for task in sample_tasks() {
        match store.insert(task) {
            Ok(()) => {}
            Err(StoreError::AlreadyExists(_)) => {}
            Err(error) => return Err(error),
        }
    }

    Ok(())
}
```

这里与第三周相同：忽略重复 ID 只是为了让 JSONL 演示可以重复执行，不代表所有业务都应忽略重复新增。

### 完整示例：显示一次查询来源

```rust
use crate::cache::{CachedTaskStore, CacheStats};

fn query<S: TaskStore>(
    cached: &mut CachedTaskStore<S>,
    id: &str,
) -> Result<(), StoreError> {
    let before = cached.stats();
    let task = cached.get(id)?;
    let after = cached.stats();

    let result = if after.hits > before.hits {
        "HIT "
    } else {
        "MISS"
    };

    match task {
        Some(task) => println!("{result} {id}: {}", task.input),
        None => println!("{result} {id}: 不存在"),
    }

    println!(
        "  cache_len={}, hits={}, misses={}, evictions={}",
        cached.cache_len(),
        after.hits,
        after.misses,
        after.evictions,
    );

    Ok(())
}
```

通过比较查询前后的 `hits`，可以判断这次结果来自缓存还是底层仓库。任务不存在也属于 miss，但最终不会写入缓存。

### 代码填空 09：复用通用缓存层

```rust
fn run_demo<S: ____>(store: S) -> Result<(), StoreError> {
    let mut cached = CachedTaskStore::new(store, 2);

    for id in ["alpha", "alpha", "beta", "gamma", "beta", "alpha"] {
        query(&mut cached, id)?;
    }

    let stats: CacheStats = cached.stats();
    println!("最终统计：{stats:?}");
    Ok(())
}
```

本空与 `CachedTaskStore<S>` 的定义一样，要求泛型类型实现第三周的仓库接口。

### 完整示例：选择底层仓库

```rust
use crate::store::{JsonlTaskStore, MemoryTaskStore};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().unwrap_or_else(|| "memory".to_string());

    match backend.as_str() {
        "memory" => {
            let mut store = MemoryTaskStore::default();
            seed(&mut store)?;
            run_demo(store)?;
        }
        "jsonl" => {
            let path = args.next().unwrap_or_else(|| "examples/store.jsonl".to_string());
            let mut store = JsonlTaskStore::load(Path::new(&path))?;
            seed(&mut store)?;
            run_demo(store)?;
        }
        other => {
            eprintln!("未知仓库：{other}；请使用 memory 或 jsonl");
            std::process::exit(1);
        }
    }

    Ok(())
}
```

执行：

```bash
cargo run -- memory
cargo run -- jsonl examples/store.jsonl
cargo run -- jsonl examples/store.jsonl
```

两种仓库的最终统计必须相同：

```text
最终统计：CacheStats { hits: 2, misses: 4, evictions: 2 }
```

JSONL 仓库重启后，缓存会清空，但任务文件仍在。因此再次运行时统计仍然相同：持久化保留任务，缓存只保留当前进程内的临时副本。

---

## 14. 使用教程提供的测试验收

### 先理解：测试分别保护哪些承诺

- 顺序测试：证明命中会改变淘汰对象；
- 零容量测试：证明边界配置不会破坏不变量；
- 集成测试：证明泛型缓存层能复现完整统计；
- 写入测试：证明更新和删除后不会读到旧任务。

这些测试不能只检查“最终长度小于容量”，因为一个顺序错误的实现也可能满足长度条件。

### 测试一：命中改变淘汰顺序

在 `src/cache.rs` 末尾加入测试模块：

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskKind, TaskState};
    use crate::store::MemoryTaskStore;

    fn task(id: &str) -> Task {
        Task {
            id: id.to_string(),
            kind: TaskKind::Echo,
            dependencies: Vec::new(),
            input: "input".to_string(),
            history: vec![TaskState::Pending],
        }
    }

    #[test]
    fn hit_changes_eviction_order() {
        let mut cache = LruCache::new(2);
        cache.put(task("alpha"));
        cache.put(task("beta"));

        assert!(cache.get("alpha").is_some());
        cache.put(task("gamma"));

        assert!(cache.tasks.contains_key("alpha"));
        assert!(!cache.tasks.contains_key("beta"));
        assert!(cache.tasks.contains_key("gamma"));

        assert_eq!(
            cache.stats(),
            CacheStats {
                hits: 1,
                misses: 0,
                evictions: 1,
            }
        );
    }
}
```

### 测试二：容量为 0

在同一个测试模块末尾、最后一个 `}` 之前加入：

```rust
    #[test]
    fn zero_capacity_disables_storage() {
        let mut cache = LruCache::new(0);
        cache.put(task("alpha"));

        assert!(cache.is_empty());
        assert!(cache.get("alpha").is_none());
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().evictions, 0);
    }
```

### 测试三：完整查询序列

继续在同一模块中加入：

```rust
    #[test]
    fn cached_store_matches_expected_stats() {
        let mut store = MemoryTaskStore::default();

        for id in ["alpha", "beta", "gamma"] {
            store.insert(task(id)).unwrap();
        }

        let mut cached = CachedTaskStore::new(store, 2);

        for id in ["alpha", "alpha", "beta", "gamma", "beta", "alpha"] {
            assert_eq!(cached.get(id).unwrap().unwrap().id, id);
        }

        assert_eq!(
            cached.stats(),
            CacheStats {
                hits: 2,
                misses: 4,
                evictions: 2,
            }
        );
    }
```

### 测试四：更新和删除不会留下旧值

继续在同一模块中加入：

```rust
    #[test]
    fn writes_keep_cache_consistent() {
        let store = MemoryTaskStore::default();
        let mut cached = CachedTaskStore::new(store, 2);

        cached.insert(task("alpha")).unwrap();

        let mut updated = task("alpha");
        updated.input = "updated".to_string();
        cached.update(updated).unwrap();

        let current = cached.get("alpha").unwrap().unwrap();
        assert_eq!(current.input, "updated");

        cached.remove("alpha").unwrap();
        assert!(cached.get("alpha").unwrap().is_none());
    }
```

最后一个测试不需要另外创建文件，也不依赖查询顺序碰巧命中；它直接检查写入后的业务结果。

---

## 15. 算法记录与复杂度

### 输入与输出

- 输入：任务 ID、任务写入操作、缓存容量；
- 输出：缓存中的任务引用，或由缓存查询层返回的独立任务；
- 辅助输出：命中、未命中和淘汰统计。

### 核心不变量

- Map 与 Deque 始终保存相同 ID 集合；
- Deque 无重复 ID；
- 队头最久未使用，队尾最近使用；
- 命中和已有值更新都会把 ID 移到队尾；
- 新增导致超容量前只淘汰队头一项；
- 底层写入失败时不改变缓存；
- 删除成功后缓存中不再存在该 ID。

### 时间复杂度

设当前缓存容量为 \(k\)：

- Map 按键判断：平均 \(O(1)\)；
- `touch` 查找并移除 Deque 元素：\(O(k)\)；
- 缓存命中：\(O(k)\)，因为需要更新顺序；
- 新键插入且无需移动顺序：平均 \(O(1)\)；
- 淘汰队头并删除 Map：平均 \(O(1)\)；
- 主动失效：\(O(k)\)。

### 空间复杂度

Map 与 Deque 各保存一份 ID，任务内容只在缓存 Map 中保存一份：

\[
O(k)
\]

不计任务自身字符串和 Vec 内容的大小。

### 本周实现的适用边界

- 适合理解 LRU、测试淘汰顺序和小容量缓存；
- 不适合宣称所有操作都是 O(1)；
- 不适合多线程共享，`Arc<Mutex<...>>` 会在后续并发阶段讨论；
- 不解决 TTL 过期、负缓存和分布式一致性；
- 不用 unsafe 强行实现链表来追求早期优化。

---

## 16. 常见误区检查

### “读取任务为什么修改了缓存？”

修改的是 recency 和统计，不是任务业务内容。LRU 的读取本来就带状态更新。

### “为什么命中后反而有 O(k) 操作？”

这是当前数据结构选择的代价。HashMap 找到任务快，但 VecDeque 找到并移动 ID 需要扫描。算法正确与复杂度最优是两件事。

### “能否删除 `touch` 让查询更快？”

不能。删除后只剩 FIFO，测试中的淘汰对象会改变，LRU 语义被破坏。

### “能否在更新仓库前先更新缓存？”

不建议。底层失败后，缓存会包含未保存的新值。本周选择先写仓库，再维护缓存。

### “能否把所有 `clone()` 删除？”

需要同时重新设计返回值、缓存持有方式和调用方所有权。不能只删除复制而不解决数据由谁持有。

---

## 17. 本周验收清单

### 功能与算法

- [ ] 所有 `____` 均已补全；
- [ ] `alpha` 命中后，下一次淘汰的是 `beta`；
- [ ] 最终统计为 2 次命中、4 次未命中、2 次淘汰；
- [ ] 容量为 0 时不保存任务；
- [ ] 更新已有缓存不会增加长度或重复 ID；
- [ ] 删除后再次查询不会返回旧任务；
- [ ] Map 与 Deque 始终保存相同 ID 集合。

### Rust 知识

- [ ] 能解释 LRU 的 `get` 为什么需要 `&mut self`；
- [ ] 能解释为什么缓存层返回独立 `Task`；
- [ ] 能解释 `CachedTaskStore<S: TaskStore>` 的复用价值；
- [ ] 能指出每一处 `clone()` 的具体所有权用途；
- [ ] 能说明为什么本周不直接实现旧 `TaskStore`；
- [ ] 能解释为什么暂不缓存分页结果。

### 工程验收

- [ ] `cargo test` 的 18 项测试全部通过（`model` 11 项 + `store` 3 项 + `cache` 4 项）；
- [ ] `cargo fmt --check` 通过；
- [ ] `cargo clippy --all-targets -- -D warnings` 通过；
- [ ] memory 与 jsonl 两种命令输出统计一致；
- [ ] JSONL 命令重复执行后结果仍一致；
- [ ] 没有通过删除 `touch`、测试或错误分支绕过问题。

---

## 18. 最终交付物

```text
week04-lru-query/
├── Cargo.toml
├── examples/
│   ├── cycle-tasks.jsonl
│   ├── dag-tasks.jsonl
│   ├── duplicate-dependency.jsonl
│   ├── invalid-tasks.jsonl
│   ├── self-dependency.jsonl
│   ├── store.jsonl        # 运行 JSONL 演示后生成或更新
│   ├── tasks.jsonl
│   └── unknown-dependency.jsonl
└── src/
    ├── main.rs
    ├── model.rs
    ├── inspector.rs       # 第三周复制保留，本周入口不加载
    ├── graph.rs           # 第三周复制保留，本周入口不加载
    ├── store.rs
    └── cache.rs
```

下一周将开始多线程任务执行：使用 `Arc`、`Mutex` 和 channel 共享任务状态，并明确哪些数据可以跨线程、哪些操作必须互斥。
