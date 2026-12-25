mod cache;
mod model;
// 本周演示只使用仓库的 get/insert/update/remove，不再调用分页结果。
#[allow(dead_code)]
mod store;

use crate::cache::{CacheStats, CachedTaskStore};
use crate::model::{Task, TaskKind, TaskState};
use crate::store::{JsonlTaskStore, MemoryTaskStore, StoreError, TaskStore};
use std::path::Path;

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

fn query<S: TaskStore>(cached: &mut CachedTaskStore<S>, id: &str) -> Result<(), StoreError> {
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

fn run_demo<S: TaskStore>(store: S) -> Result<(), StoreError> {
    let mut cached = CachedTaskStore::new(store, 2);

    for id in ["alpha", "alpha", "beta", "gamma", "beta", "alpha"] {
        query(&mut cached, id)?;
    }

    let stats: CacheStats = cached.stats();
    println!("最终统计：{stats:?}");
    Ok(())
}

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
            let path = args
                .next()
                .unwrap_or_else(|| "examples/store.jsonl".to_string());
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
