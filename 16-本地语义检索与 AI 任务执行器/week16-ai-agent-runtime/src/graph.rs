use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub id: String,
    pub query: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Error)]
pub enum GraphError {
    #[error("重复任务 ID：{0}")]
    Duplicate(String),

    #[error("任务 {task} 依赖不存在的 {dependency}")]
    MissingDependency { task: String, dependency: String },

    #[error("依赖图中存在循环，剩余任务：{0:?}")]
    Cycle(Vec<String>),
}

pub fn topological_order(tasks: &[TaskSpec]) -> Result<Vec<String>, GraphError> {
    let mut ids = BTreeSet::new();
    let mut indegree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for task in tasks {
        if !ids.insert(task.id.clone()) {
            return Err(GraphError::Duplicate(task.id.clone()));
        }
        indegree.insert(task.id.clone(), task.dependencies.len());
        dependents.entry(task.id.clone()).or_default();
    }

    for task in tasks {
        for dependency in &task.dependencies {
            if !ids.contains(dependency) {
                return Err(GraphError::MissingDependency {
                    task: task.id.clone(),
                    dependency: dependency.clone(),
                });
            }
            dependents
                .entry(dependency.clone())
                .or_default()
                .push(task.id.clone());
        }
    }

    // BTreeSet 每次弹出字典序最小的就绪任务，保证稳定拓扑顺序。
    let mut ready: BTreeSet<String> = indegree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(id, _)| id.clone())
        .collect();
    let mut output = Vec::new();

    while let Some(id) = ready.pop_first() {
        output.push(id.clone());

        if let Some(children) = dependents.get(&id) {
            for child in children {
                let degree = indegree.get_mut(child).expect("依赖已验证");
                *degree -= 1;
                if *degree == 0 {
                    ready.insert(child.clone());
                }
            }
        }
    }

    if output.len() != tasks.len() {
        let remaining = indegree
            .into_iter()
            .filter(|(_, degree)| *degree > 0)
            .map(|(id, _)| id)
            .collect();
        return Err(GraphError::Cycle(remaining));
    }

    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, dependencies: &[&str]) -> TaskSpec {
        TaskSpec {
            id: id.to_owned(),
            query: "query".to_owned(),
            dependencies: dependencies.iter().map(|id| id.to_string()).collect(),
        }
    }

    #[test]
    fn stable_order_and_cycle_detection() {
        let order =
            topological_order(&[task("c", &["a"]), task("b", &[]), task("a", &[])]).unwrap();
        assert_eq!(order, vec!["a", "b", "c"]);

        assert!(matches!(
            topological_order(&[task("a", &["b"]), task("b", &["a"])]),
            Err(GraphError::Cycle(_))
        ));

        assert!(matches!(
            topological_order(&[task("a", &["missing"])]),
            Err(GraphError::MissingDependency { .. })
        ));
    }
}
