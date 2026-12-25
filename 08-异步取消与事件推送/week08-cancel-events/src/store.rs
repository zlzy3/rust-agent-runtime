use crate::model::Task;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::fs::File;
use std::io;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::ops::Bound::{Excluded, Unbounded};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[allow(dead_code)]
pub trait TaskStore {
    fn insert(&mut self, task: Task) -> Result<(), StoreError>;

    fn get(&self, id: &str) -> Result<Option<&Task>, StoreError>;

    fn update(&mut self, task: Task) -> Result<(), StoreError>;

    fn remove(&mut self, id: &str) -> Result<Task, StoreError>;

    fn list(&self, cursor: Option<&str>, limit: usize) -> Result<TaskPage, StoreError>;
}

#[derive(Debug, Serialize)]
pub struct TaskPage {
    pub items: Vec<Task>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("任务 {0} 已存在")]
    AlreadyExists(String),

    #[error("I/O 错误: {0}")]
    Io(#[from] io::Error),

    #[error("JSON 编码失败: {0}")]
    Encode(#[from] serde_json::Error),

    #[error("任务 {0} 不存在")]
    NotFound(String),

    #[error("limit 必须在 1..=100 之间")]
    InvalidLimit,

    #[error("任务 {id} 不合法：{message}")]
    InvalidTask { id: String, message: String },

    #[error("第 {line} 行任务不合法：{message}")]
    InvalidLine { line: usize, message: String },

    #[error("第 {line} 行 JSON 解析失败：{source}")]
    JsonLine {
        line: usize,
        #[source]
        source: serde_json::Error,
    },
}

fn insert_task(tasks: &mut BTreeMap<String, Task>, task: Task) -> Result<(), StoreError> {
    task.validate().map_err(|message| StoreError::InvalidTask {
        id: task.id.clone(),
        message,
    })?;

    if tasks.contains_key(&task.id) {
        return Err(StoreError::AlreadyExists(task.id));
    }

    // BTreeMap 和 Task 都需要持有 ID，因此这里复制键。
    tasks.insert(task.id.clone(), task);
    Ok(())
}

fn get_task<'a>(tasks: &'a BTreeMap<String, Task>, id: &str) -> Option<&'a Task> {
    tasks.get(id)
}

fn update_task(tasks: &mut BTreeMap<String, Task>, task: Task) -> Result<(), StoreError> {
    task.validate().map_err(|message| StoreError::InvalidTask {
        id: task.id.clone(),
        message,
    })?;

    if !tasks.contains_key(&task.id) {
        return Err(StoreError::NotFound(task.id));
    }

    tasks.insert(task.id.clone(), task);
    Ok(())
}

fn remove_task(tasks: &mut BTreeMap<String, Task>, id: &str) -> Result<Task, StoreError> {
    tasks
        .remove(id)
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
}

fn page_tasks(
    tasks: &BTreeMap<String, Task>,
    cursor: Option<&str>,
    limit: usize,
) -> Result<TaskPage, StoreError> {
    if !(1..=100).contains(&limit) {
        return Err(StoreError::InvalidLimit);
    }

    let range = match cursor {
        Some(id) => tasks.range::<str, _>((Excluded(id), Unbounded)),
        None => tasks.range::<str, _>(..),
    };

    let mut items: Vec<Task> = range
        .take(limit + 1)
        .map(|(_, task)| task.clone())
        .collect();

    let next_cursor = if items.len() > limit {
        items.truncate(limit);

        // 下一页从当前页最后一项之后开始。
        items.last().map(|task| task.id.clone())
    } else {
        None
    };

    Ok(TaskPage { items, next_cursor })
}

#[derive(Default)]
pub struct MemoryTaskStore {
    tasks: BTreeMap<String, Task>,
}

impl TaskStore for MemoryTaskStore {
    fn insert(&mut self, task: Task) -> Result<(), StoreError> {
        insert_task(&mut self.tasks, task)
    }

    fn get(&self, id: &str) -> Result<Option<&Task>, StoreError> {
        Ok(get_task(&self.tasks, id))
    }

    fn update(&mut self, task: Task) -> Result<(), StoreError> {
        update_task(&mut self.tasks, task)
    }

    fn remove(&mut self, id: &str) -> Result<Task, StoreError> {
        remove_task(&mut self.tasks, id)
    }

    fn list(&self, cursor: Option<&str>, limit: usize) -> Result<TaskPage, StoreError> {
        page_tasks(&self.tasks, cursor, limit)
    }
}

pub struct JsonlTaskStore {
    path: PathBuf,
    tasks: BTreeMap<String, Task>,
}

impl JsonlTaskStore {
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        let file = match File::open(path) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(StoreError::Io(error)),
        };

        let mut tasks = BTreeMap::new();

        if let Some(file) = file {
            for (index, line) in BufReader::new(file).lines().enumerate() {
                let line_number = index + 1;
                let line = line?;

                if line.trim().is_empty() {
                    continue;
                }

                let task: Task =
                    serde_json::from_str(&line).map_err(|source| StoreError::JsonLine {
                        line: line_number,
                        source,
                    })?;

                task.validate().map_err(|message| StoreError::InvalidLine {
                    line: line_number,
                    message,
                })?;

                // 在移动 task 前保留拥有所有权的 ID。
                let id = task.id.clone();

                if tasks.contains_key(&id) {
                    return Err(StoreError::AlreadyExists(id));
                }

                tasks.insert(id, task);
            }
        }

        Ok(Self {
            path: path.to_path_buf(),
            tasks,
        })
    }

    fn commit(&mut self, candidate: BTreeMap<String, Task>) -> Result<(), StoreError> {
        persist_tasks(&self.path, &candidate)?;

        // 持久化成功后才替换当前内存索引。
        self.tasks = candidate;
        Ok(())
    }
}

fn persist_tasks(path: &Path, tasks: &BTreeMap<String, Task>) -> Result<(), StoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut writer = BufWriter::new(File::create(path)?);

    // BTreeMap::values 按任务 ID 顺序产生 &Task。
    for task in tasks.values() {
        serde_json::to_writer(&mut writer, task)?;
        writer.write_all(b"\n")?;
    }

    writer.flush()?;
    Ok(())
}

impl TaskStore for JsonlTaskStore {
    fn insert(&mut self, task: Task) -> Result<(), StoreError> {
        let mut candidate = self.tasks.clone();
        insert_task(&mut candidate, task)?;
        self.commit(candidate)
    }

    fn update(&mut self, task: Task) -> Result<(), StoreError> {
        let mut candidate = self.tasks.clone();
        update_task(&mut candidate, task)?;
        self.commit(candidate)
    }

    fn remove(&mut self, id: &str) -> Result<Task, StoreError> {
        let mut candidate = self.tasks.clone();
        let removed = remove_task(&mut candidate, id)?;
        self.commit(candidate)?;
        Ok(removed)
    }

    fn get(&self, id: &str) -> Result<Option<&Task>, StoreError> {
        Ok(get_task(&self.tasks, id))
    }

    fn list(&self, cursor: Option<&str>, limit: usize) -> Result<TaskPage, StoreError> {
        page_tasks(&self.tasks, cursor, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskKind, TaskState};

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
    fn memory_store_supports_crud() {
        let mut store = MemoryTaskStore::default();

        store.insert(task("alpha")).unwrap();
        assert!(store.get("alpha").unwrap().is_some());

        let mut updated = task("alpha");
        updated.input = "updated".to_string();
        store.update(updated).unwrap();

        assert_eq!(store.get("alpha").unwrap().unwrap().input, "updated");

        store.remove("alpha").unwrap();
        assert!(store.get("alpha").unwrap().is_none());
    }

    #[test]
    fn pagination_is_stable() {
        let mut store = MemoryTaskStore::default();

        for id in ["delta", "beta", "alpha", "gamma"] {
            store.insert(task(id)).unwrap();
        }

        let first = store.list(None, 2).unwrap();
        let first_ids: Vec<&str> = first.items.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(first_ids, vec!["alpha", "beta"]);
        assert_eq!(first.next_cursor.as_deref(), Some("beta"));

        let second = store.list(first.next_cursor.as_deref(), 2).unwrap();
        let second_ids: Vec<&str> = second.items.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(second_ids, vec!["delta", "gamma"]);
        assert_eq!(second.next_cursor, None);
    }

    #[test]
    fn jsonl_store_reloads_tasks() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tasks.jsonl");

        {
            let mut store = JsonlTaskStore::load(&path).unwrap();
            store.insert(task("alpha")).unwrap();
            store.insert(task("beta")).unwrap();
        }

        // 上一个 store 已释放，这里模拟重新启动程序。
        let store = JsonlTaskStore::load(&path).unwrap();
        let page = store.list(None, 10).unwrap();

        let ids: Vec<&str> = page.items.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "beta"]);
    }
}
