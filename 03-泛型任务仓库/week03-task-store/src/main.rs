mod model;
mod store;

use crate::model::{Task, TaskKind, TaskState};
use crate::store::{JsonlTaskStore, MemoryTaskStore, StoreError, TaskPage, TaskStore};
use std::path::Path;

fn print_page(title: &str, page: &TaskPage) {
    println!("{title}");

    for task in &page.items {
        println!("- {}", task.id);
    }

    println!("下一页游标：{:?}", page.next_cursor);
}

fn run_demo<S: TaskStore>(store: &mut S) -> Result<(), StoreError> {
    for task in sample_tasks() {
        match store.insert(task) {
            Ok(()) => {}
            Err(StoreError::AlreadyExists(_)) => {}
            Err(error) => return Err(error),
        }
    }

    let first = store.list(None, 2)?;
    print_page("第一页", &first);

    let second = store.list(first.next_cursor.as_deref(), 2)?;
    print_page("第二页", &second);

    Ok(())
}

fn sample_tasks() -> Vec<Task> {
    ["alpha", "beta", "gamma", "delta"]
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().unwrap_or_else(|| "memory".to_string());

    match backend.as_str() {
        "memory" => {
            let mut store = MemoryTaskStore::default();
            run_demo(&mut store)?;
        }
        "jsonl" => {
            let path = args
                .next()
                .unwrap_or_else(|| "examples/store.jsonl".to_string());
            let mut store = JsonlTaskStore::load(Path::new(&path))?;
            run_demo(&mut store)?;
        }
        other => {
            eprintln!("未知仓库：{other}；请使用 memory 或 jsonl");
            std::process::exit(1);
        }
    }

    Ok(())
}
