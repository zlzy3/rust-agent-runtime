# 第 14 周：把 Rust 性能交给 Python 调用——PyO3 扩展

> 本周目标：把第十三周扫描器封装为 Python 扩展，提供可复用 Scanner、单条与批量接口、结构化结果、Python 异常映射，以及逐条调用和批量调用的真实性能对比。

## 1. 本周要交付什么

项目名：`week14-python-scanner`

运行方式：

```bash
# 在虚拟环境中构建并安装扩展
maturin develop --release

# Python API 示例
python python/example.py

# 异常与结果一致性测试
python -m unittest python/test_api.py

# 逐条与批量调用基准
python python/benchmark.py

# Rust 核心测试仍应通过
cargo test
```

Python 使用方式：

```python
from week14_python_scanner import Scanner

scanner = Scanner(["aba", "ba", "bab", "aba"])
print(scanner.scan("ababa", "aho"))
print(scanner.scan_batch(["ababa", "Rust"], "naive"))
```

最终能力：

- 使用 PyO3 暴露 Rust 类与函数；
- Python Scanner 长期持有 MultiScanner，自动机只构建一次；
- 单条扫描返回 `(pattern_index, start, end)` 元组列表；
- 批量扫描返回与输入顺序一致的列表；
- 支持 naive 与 aho 两种算法；
- 将空模式、换行模式和未知算法转换为 ValueError；
- 将文本扫描期间允许释放 GIL 的代码放在安全 PyO3 API 中；
- 使用 Python unittest 验证异常输入不会导致解释器崩溃；
- 使用 perf_counter 与多轮中位数比较逐条和批量调用；
- 本周业务代码不写任何 unsafe。

**本周学习主线：模块配置 → Python 类拥有 Rust 扫描器 → 参数与错误转换 → 结果返回 → GIL → 批量接口 → 跨语言基准。**

---

## 2. 先理解：跨语言调用不是零成本

一次 Python 调用可能包含：

```text
Python 参数提取与 UTF-8 检查
  ↓
Rust 扫描计算
  ↓
Rust Vec 结果分配
  ↓
创建 Python list 与 tuple
  ↓
Python 引用计数和对象管理
```

即使文本扫描内部使用切片，最终结果仍需要转换为 Python 对象。批量接口主要减少：

- Python → Rust 调用次数；
- 参数提取与错误分支的固定成本；
- GIL 释放/恢复的重复次数；
- 函数调用与调度开销。

批量接口不会消除：

- 每条文本的扫描成本；
- 每个匹配结果的 Python 对象创建；
- 返回大量数据所需的内存；
- 自动机首次构建成本。

---

## 3. 本周练习规则

- 每个知识点先解释目的，再给完整示例和同构填空；
- 每个 `____` 所需名称、规则或 API 都在附近出现；
- 不使用裸指针在 Python 与 Rust 之间传递文本；
- 不把 Rust panic 当作正常参数校验；
- 不在返回结果后还让 Rust 引用临时 Python 数据；
- 不把批量接口写成后台修改输入列表；
- 不在每次 scan 中重新构建自动机；
- 不把一次本机基准写成普遍性能结论；
- 能用 PyO3 安全接口就不写 unsafe；
- 测试输入、异常和预期结果由教程提供。

---

## 4. 复制扫描器并配置扩展模块

复制第十三周项目：

```powershell
Copy-Item -Recurse week13-log-scanner week14-python-scanner
cd week14-python-scanner
```

修改 Cargo.toml：

```toml
[package]
name = "week14-python-scanner"
version = "0.1.0"
edition = "2024"

[lib]
name = "week14_python_scanner"
crate-type = ["cdylib", "rlib"]

[features]
default = []
extension-module = ["pyo3/extension-module"]

[dependencies]
aho-corasick = "1"
thiserror = "2"
pyo3 = "0.30"

[dev-dependencies]
criterion = "0.5"

[[bench]]
name = "scan"
harness = false
```

- `cdylib` 生成 Python 可加载的动态库；
- `rlib` 保留 Rust 测试与 benchmark 使用；
- extension-module 只在构建 Python 扩展时启用，减少普通 cargo test 的链接差异。

本教程使用 `pyo3 = "0.30"`：PyO3 0.23 最高支持 Python 3.13，在 Python 3.14 环境会直接构建失败；PyO3 0.30 支持 Python 3.14，并把释放 GIL 的方法命名为 `Python::detach`（旧版为 `allow_threads`），后文统一使用 `detach`。

将原 `src/main.rs` 中的导入改为：

```rust
use week14_python_scanner::{Algorithm, MultiScanner, PatternMatch};
```

将 `benches/scan.rs` 中的导入改为：

```rust
use week14_python_scanner::{Algorithm, MultiScanner};
```

### pyproject.toml

创建：

```toml
[build-system]
requires = ["maturin>=1.7,<2.0"]
build-backend = "maturin"

[project]
name = "week14-python-scanner"
version = "0.1.0"
requires-python = ">=3.9"

[tool.maturin]
features = ["extension-module"]
```

### 准备虚拟环境

Windows：

```powershell
python -m venv .venv
.venv\Scripts\python -m pip install --upgrade pip maturin
.venv\Scripts\maturin develop --release
```

如果虚拟环境中没有 pip（例如部分精简 Python 发行版出现 `No module named pip`），先执行 `.venv\Scripts\python -m ensurepip --upgrade` 再安装 maturin。

macOS / Linux：

```bash
python3 -m venv .venv
.venv/bin/python -m pip install --upgrade pip maturin
.venv/bin/maturin develop --release
```

后续命令都使用同一个虚拟环境中的 Python。

---

## 5. 知识点一：定义 Python 类拥有 Rust 扫描器

### 先理解：为什么使用 pyclass

如果用自由函数每次接收 patterns 并调用 MultiScanner::new，每条日志都会重新构建自动机。Python Scanner 对象内部持有 Rust MultiScanner，可以让多次 scan 共享同一自动机。

在第十三周 `src/lib.rs` 末尾加入：

```rust
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

#[pyclass(name = "Scanner")]
struct PyScanner {
    scanner: MultiScanner,
}
```

Python 看到的类名是 Scanner，Rust 内部名称是 PyScanner。

### 完整示例：跨语言错误映射

继续加入：

```rust
fn config_error(error: ScanError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

fn parse_python_algorithm(value: &str) -> PyResult<Algorithm> {
    match value {
        "naive" => Ok(Algorithm::Naive),
        "aho" => Ok(Algorithm::AhoCorasick),
        _ => Err(PyValueError::new_err("algorithm 必须是 'naive' 或 'aho'")),
    }
}
```

ScanError 已实现 Display，可以直接转成 Python 可见错误消息。错误字符串不携带裸指针或 Rust 内部地址。

### 代码填空 01：Python 构造函数

继续加入：

```rust
#[pymethods]
impl PyScanner {
    #[new]
    fn new(patterns: Vec<String>) -> PyResult<Self> {
        let scanner = MultiScanner::____(patterns).map_err(config_error)?;
        Ok(Self { scanner })
    }

    #[getter]
    fn pattern_count(&self) -> usize {
        self.scanner.patterns().len()
    }

    // 后续 scan 与 scan_batch 继续放在这个 impl 中。
```

本空使用第十三周构造器 `new`。

Vec<String> 将 Python 字符串序列转换为 Rust 拥有的模式列表。构造成功后，Python Scanner 拥有 Rust 对象；Python 对象释放时，Rust 字段也随之 Drop。

---

## 6. 知识点二：单条扫描与结构化结果

### 结果约定

每个匹配转换为：

```python
(pattern_index, start, end)
```

返回示例：

```python
[(0, 0, 3), (3, 0, 3), (1, 1, 3)]
```

这种格式比返回自定义 PyClass 更短，适合本周聚焦 FFI 成本；后续若字段增多，可再改为具名数据类。

### 代码填空 02：扫描并转换元组

继续在同一个 `#[pymethods] impl PyScanner` 中加入：

```rust
    fn scan(
        &self,
        py: Python<'_>,
        text: &str,
        algorithm: &str,
    ) -> PyResult<Vec<(usize, usize, usize)>> {
        let algorithm = parse_python_algorithm(algorithm)?;

        let matches = py.detach(|| self.scanner.scan(text, algorithm));

        Ok(matches
            .into_iter()
            .map(|item| (item.____, item.start, item.end))
            .collect())
    }
```

本空填写匹配的模式索引字段 `pattern_index`。还要注意两段所有权：

- text 在调用期间作为 &str 使用，不被 Rust 保存；
- 返回值是全新的 Vec 与元组，转换为 Python list/tuple，不引用 Rust 扫描结果内存。

### detach 的作用

扫描期间释放 GIL，其他 Python 线程可以运行；返回前重新获取 GIL，再创建 Python 对象。

它不是让当前调用立即变成并行任务，调用方仍会等待结果。是否真正改善吞吐还取决于 Python 线程与工作负载。

---

## 7. 知识点三：批量扫描保持输入顺序

### 先理解：批量不是把文本拼接起来

不能把所有文本用空格拼接后扫描，因为：

- 会改变偏移；
- 可能制造跨文本匹配；
- 无法自然恢复每条结果；
- 模式语义发生变化。

本周在 Rust 内逐条扫描，返回 `Vec<Vec<tuple>>`，外层顺序与输入完全一致。

### 代码填空 03：批量接口

继续在同一个 `#[pymethods] impl PyScanner` 中加入：

```rust
    fn scan_batch(
        &self,
        py: Python<'_>,
        texts: Vec<String>,
        algorithm: &str,
    ) -> PyResult<Vec<Vec<(usize, usize, usize)>>> {
        let algorithm = parse_python_algorithm(algorithm)?;

        let batches = py.detach(|| {
            texts
                .____()
                .map(|text| self.scanner.scan(text, algorithm))
                .collect::<Vec<_>>()
        });

        Ok(batches
            .into_iter()
            .map(|matches| {
                matches
                    .into_iter()
                    .map(|item| (item.pattern_index, item.start, item.end))
                    .collect()
            })
            .collect())
    }
}
```

本空填写借用迭代器方法 `iter()`。注意只释放一次 GIL，Rust 循环中不再反复跨语言调用。

texts 是 Rust 拥有的 Vec<String>，扫描结束后统一释放；输出顺序由 iter().map().collect() 保持。

---

## 8. 知识点四：提供一次性函数用于比较构建成本

### 完整示例：scan_once

继续加入：

```rust
#[pyfunction]
fn scan_once(
    py: Python<'_>,
    text: &str,
    patterns: Vec<String>,
    algorithm: &str,
) -> PyResult<Vec<(usize, usize, usize)>> {
    let algorithm = parse_python_algorithm(algorithm)?;
    let scanner = MultiScanner::new(patterns).map_err(config_error)?;
    let matches = py.detach(|| scanner.scan(text, algorithm));

    Ok(matches
        .into_iter()
        .map(|item| (item.pattern_index, item.start, item.end))
        .collect())
}
```

scan_once 适合一次性任务，但每次都会构建自动机。Python benchmark 会分别测量 Scanner 构建和复用扫描，不把二者混为一项。

---

## 9. 知识点五：注册 Python 模块

### 代码填空 04：注册类与函数

继续加入：

```rust
#[pymodule]
fn week14_python_scanner(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<____>()?;
    module.add_function(wrap_pyfunction!(scan_once, module)?)?;
    Ok(())
}
```

本空填写需要暴露给 Python 的 Rust 类 `PyScanner`。

模块函数名必须与 `[lib] name = "week14_python_scanner"` 一致，否则动态库导出初始化符号与 Python import 名称不匹配。

### 当前完整 Python API

```text
Scanner(patterns)
Scanner.pattern_count
Scanner.scan(text, algorithm)
Scanner.scan_batch(texts, algorithm)
scan_once(text, patterns, algorithm)
```

---

## 10. Python 示例

创建 `python/example.py`：

```python
from week14_python_scanner import Scanner, scan_once

patterns = ["aba", "ba", "bab", "aba"]
scanner = Scanner(patterns)

print("pattern_count =", scanner.pattern_count)
print("single =", scanner.scan("ababa", "aho"))
print("batch =", scanner.scan_batch(["ababa", "Rust"], "naive"))
print("once =", scan_once("ababa", patterns, "aho"))

try:
    Scanner([""])
except ValueError as error:
    print("空模式被转换为 ValueError：", error)
```

预期 single 与 once 都是：

```python
[(0, 0, 3), (3, 0, 3), (1, 1, 3), (2, 1, 4), (0, 2, 5), (3, 2, 5), (1, 3, 5)]
```

batch 第一项与 single 相同，第二项为空列表。

---

## 11. Python 异常与一致性测试

创建 `python/test_api.py`：

```python
import unittest
from week14_python_scanner import Scanner, scan_once


class ScannerTests(unittest.TestCase):
    def setUp(self):
        self.scanner = Scanner(["aba", "ba", "bab", "aba"])

    def test_overlap_and_duplicates(self):
        expected = [
            (0, 0, 3),
            (3, 0, 3),
            (1, 1, 3),
            (2, 1, 4),
            (0, 2, 5),
            (3, 2, 5),
            (1, 3, 5),
        ]
        self.assertEqual(self.scanner.pattern_count, 4)
        self.assertEqual(self.scanner.scan("ababa", "aho"), expected)
        self.assertEqual(self.scanner.scan("ababa", "naive"), expected)

    def test_batch_preserves_order(self):
        texts = ["ababa", "Rust", "ba"]
        batch = self.scanner.scan_batch(texts, "aho")
        singles = [self.scanner.scan(text, "aho") for text in texts]
        self.assertEqual(batch, singles)

    def test_empty_pattern_is_value_error(self):
        with self.assertRaises(ValueError):
            Scanner(["error", ""])

    def test_multiline_pattern_is_value_error(self):
        with self.assertRaises(ValueError):
            Scanner(["two\nlines"])

    def test_unknown_algorithm_is_value_error(self):
        with self.assertRaises(ValueError):
            self.scanner.scan("ababa", "unknown")

    def test_once_matches_reused_scanner(self):
        once = scan_once("ababa", ["aba", "ba", "bab", "aba"], "aho")
        reused = self.scanner.scan("ababa", "aho")
        self.assertEqual(once, reused)


if __name__ == "__main__":
    unittest.main()
```

这些测试都在同一 Python 进程中连续触发错误。若 Rust 参数错误导致解释器崩溃，后续测试根本不会继续。

---

## 12. 知识点六：比较逐条与批量调用

### 基准设计

- 预先构造 1000 条固定日志；
- Scanner 在计时外构建；
- 先 warm up；
- 每种方式运行 5 轮；
- 使用 perf_counter_ns；
- 报告中位数，不写死耗时；
- 验证批量结果与逐条结果完全相同；
- 统计匹配总数，防止只返回少量结果造成虚假提速；
- naive 与 aho 可分别测量。

创建 `python/benchmark.py`：

```python
from statistics import median
from time import perf_counter_ns
from week14_python_scanner import Scanner

TEXTS = [
    f"line={index} error timeout warning error"
    for index in range(1_000)
]
PATTERNS = ["error", "timeout", "warning", "or"]
ROUNDS = 5


def match_count(batches):
    return sum(len(matches) for matches in batches)


def measure(function):
    samples = []
    result = None

    for _ in range(ROUNDS):
        started = perf_counter_ns()
        result = function()
        samples.append(perf_counter_ns() - started)

    return median(samples) / 1_000_000, result


def throughput(count, elapsed_ms):
    if elapsed_ms <= 0:
        return 0.0
    return count / (elapsed_ms / ____)


def run(algorithm):
    build_started = perf_counter_ns()
    scanner = Scanner(PATTERNS)
    build_ms = (perf_counter_ns() - build_started) / 1_000_000

    # 预热：避免把首次路径初始化当作稳定表现。
    scanner.scan_batch(TEXTS[:10], algorithm)

    single_ms, singles = measure(
        lambda: [scanner.scan(text, algorithm) for text in TEXTS]
    )
    batch_ms, batches = measure(
        lambda: scanner.scan_batch(TEXTS, algorithm)
    )

    assert singles == batches
    count = match_count(batches)

    print(f"algorithm = {algorithm}")
    print(f"build_ms = {build_ms:.3f}")
    print(f"single_median_ms = {single_ms:.3f}")
    print(f"batch_median_ms = {batch_ms:.3f}")
    print(f"texts = {len(TEXTS)}")
    print(f"matches = {count}")
    print(f"single_texts_per_sec = {throughput(len(TEXTS), single_ms):.2f}")
    print(f"batch_texts_per_sec = {throughput(len(TEXTS), batch_ms):.2f}")


if __name__ == "__main__":
    run("naive")
    run("aho")
```

### 代码填空 05：避免除零并解释结果

如果某次本机计时显示 0ms，throughput 返回 0.0，避免除零。本空填写毫秒到秒的换算值 `1000`。极短计时应增加文本规模或轮数，而不是把 0ms 解释为无限吞吐。

---

## 13. 如何解释结果

逐条模式可能更慢，因为进行了 1000 次 Python → Rust 调用和 1000 次 GIL 状态切换；批量模式只有一次外层调用。

但也可能出现：

- 匹配结果非常多，Python 对象创建主导成本，批量优势缩小；
- 文本很短，差异接近计时噪声；
- naive 扫描本身很慢，调用开销占比很低；
- aho 扫描很快，跨语言固定成本占比更高；
- build_ms 在短任务中超过后续全部扫描收益。

应分别回答：

1. 自动机构建多少成本？
2. Rust 算法本身多少成本？
3. 每次 Python 调用多少固定成本？
4. 返回多少匹配对象？
5. 批量是否改变结果？不应改变；
6. 是否值得为一次性短文本预建 Scanner？不一定。

---

## 14. 所有权、生命周期与 GIL 对照

| 数据 | Rust 侧形式 | 生命周期与成本 |
|---|---|---|
| 单条文本 | `&str` | 调用期间借用，不被 Scanner 保存 |
| 模式列表 | `Vec<String>` | 构造时转为 Rust 拥有数据 |
| 批量文本 | `Vec<String>` | 批量调用期间拥有，结束后释放 |
| Rust 匹配 | `Vec<PatternMatch>` | 扫描函数内拥有 |
| Python 结果 | list of tuple | 新建 Python 对象，不引用 Rust Vec |
| Scanner | `#[pyclass]` | Python 对象拥有 Rust MultiScanner |
| 配置错误 | `PyErr` | 转为 ValueError，不跨 FFI panic |
| 长扫描 | `detach` | 扫描时释放 GIL，返回前恢复 |

### 为什么结果不是零拷贝

Rust Vec 的内存由 Rust 分配器管理，而 Python list/tuple 需要 Python 对象与引用计数。不能简单把 Vec 指针交给 Python，否则释放责任和生命周期都不明确。

如果未来处理大型二进制数据，可以评估 buffer protocol、memoryview 或 NumPy，但那需要另一套所有权与生命周期设计。

---

## 15. unsafe 安全前提

本周业务代码没有 unsafe，这是主动选择：

- PyO3 负责 Python C API 的细节；
- &str 与 Vec<String> 负责文本转换；
- Bound<PyModule> 负责模块对象引用；
- PyResult 负责异常传播；
- detach 负责 GIL 作用域；
- 没有自写裸指针、手动引用计数或内存释放。

PyO3 内部实现会使用 unsafe，不等于调用者需要复制这些操作。

如果未来必须写 unsafe，每段都必须说明：

1. 指针从何处来；
2. 谁保证非空与对齐；
3. 指向内存存活多久；
4. 是否存在别名或并发修改；
5. 谁负责释放；
6. panic 时如何保持安全；
7. 为什么安全接口不能完成同一任务。

本周不能通过添加 unsafe 来“优化”基准。

---

## 16. 常见误区检查

### “PyO3 扩展是否自动比纯 Python 快？”

不一定。工作负载很小时，跨语言调用与结果转换可能抵消算法收益。必须实测。

### “批量是否减少扫描计算量？”

不减少。它主要减少调用固定成本，扫描总字节数和结果数量不变。

### “Scanner 为什么比 scan_once 更适合连续日志？”

Scanner 复用自动机，scan_once 每次重新构建。一次性短任务则未必需要承担预建对象的管理成本。

### “detach 是否让单个扫描自动并行？”

不是。它只是扫描期间允许其他 Python 线程运行，当前调用仍等待同一个扫描完成。

### “ValueError 是否等于 Rust panic？”

不是。ValueError 是预期配置错误，通过 PyResult 返回；panic 是实现异常，不应作为输入校验机制。

### “返回 Vec 元组是否还引用 Rust 内存？”

不引用。转换为 Python list/tuple 后，Rust Vec 可以安全释放。

---

## 17. 本周语法与项目功能对应

| Rust / PyO3 能力 | 本周项目用途 |
|---|---|
| `#[pyclass]` | Python 对象拥有 Rust 扫描器 |
| `#[pymethods]` | 暴露构造、属性和扫描方法 |
| `#[new]` | Python Scanner 构造 |
| `#[getter]` | pattern_count 属性 |
| `#[pyfunction]` | 一次性 scan_once |
| `#[pymodule]` | 注册扩展模块 |
| `Bound<PyModule>` | 安全操作模块对象 |
| `PyResult` | 跨语言返回结果或异常 |
| `PyValueError` | 配置与算法错误映射 |
| `detach` | 扫描期间释放 GIL |
| Vec 与迭代器 | 保持批量输入输出顺序 |
| cdylib / rlib | 同时支持 Python 扩展与 Rust 测试 |

---

## 18. 本周验收清单

### 功能与异常

- [ ] 所有 `____` 均已补全；
- [ ] maturin develop --release 能安装模块；
- [ ] Python 可以创建 Scanner 并读取 pattern_count；
- [ ] single 固定样例得到 7 条结果；
- [ ] batch 外层顺序与输入一致；
- [ ] scan_once 与复用 Scanner 结果一致；
- [ ] 空模式抛出 ValueError；
- [ ] 未知算法抛出 ValueError；
- [ ] 多次异常后 Python 进程仍可继续运行；
- [ ] naive 与 aho 结果一致。

### Rust 与 FFI 知识

- [ ] 能解释为什么 Scanner 要复用自动机；
- [ ] 能说明文本借用与模式拥有的区别；
- [ ] 能解释为什么 Python 结果不是零拷贝；
- [ ] 能说明批量减少哪些成本、不减少哪些成本；
- [ ] 能解释 detach 不等于当前任务自动并行；
- [ ] 能说明 PyResult 与 panic 的区别；
- [ ] 能说明本周为什么没有 unsafe；
- [ ] 能列出未来 unsafe 必须证明的前提。

### 工程验收

- [ ] `python python/example.py` 可执行；
- [ ] `python -m unittest python/test_api.py` 全部通过（6 项）；
- [ ] `python python/benchmark.py` 输出构建、逐条、批量和匹配数量；
- [ ] 基准断言 singles == batches；
- [ ] 基准包含预热和多轮中位数；
- [ ] `cargo test` 通过（扫描核心 5 项）；
- [ ] `cargo fmt --check` 通过；
- [ ] `cargo clippy --all-targets -- -D warnings` 通过；
- [ ] 没有通过减少匹配结果伪造批量提速；
- [ ] 没有把一次本机结果写成普遍性能结论；
- [ ] 没有新增无安全说明的 unsafe。

---

## 19. 最终交付物

```text
week14-python-scanner/
├── Cargo.toml
├── pyproject.toml
├── src/
│   ├── lib.rs
│   └── main.rs
├── benches/
│   └── scan.rs
└── python/
    ├── example.py
    ├── test_api.py
    └── benchmark.py
```

下一周将定义统一模型 Provider 接口，接入真实与离线 Mock Provider，并加入结构化输出、预算、超时重试和调用回放。
