use crate::model::Task;
use std::collections::{HashMap, HashSet, VecDeque};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GraphError {
    #[error("任务 {id} 重复出现")]
    DuplicateTask { id: String },

    #[error("任务 {id} 依赖了不存在的任务 {dependency}")]
    UnknownDependency { id: String, dependency: String },

    #[error("任务 {id} 不能依赖自身")]
    SelfDependency { id: String },

    #[error("任务 {id} 重复依赖 {dependency}")]
    DuplicateDependency { id: String, dependency: String },

    #[error("检测到循环依赖，剩余任务：{remaining:?}")]
    Cycle { remaining: Vec<String> },
}

pub fn topological_order(tasks: &[Task]) -> Result<Vec<String>, GraphError> {
    let mut indegree: HashMap<&str, usize> = HashMap::new();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();

    for task in tasks {
        let id = task.id.as_str();

        if indegree.insert(id, 0).is_some() {
            return Err(GraphError::DuplicateTask { id: id.to_string() });
        }

        dependents.insert(id, Vec::new());
    }

    for task in tasks {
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

            if !seen_dependencies.insert(dependency.as_str()) {
                return Err(GraphError::DuplicateDependency {
                    id: task.id.clone(),
                    dependency: dependency.clone(),
                });
            }

            *indegree.entry(task.id.as_str()).or_insert(0) += 1;

            dependents
                .entry(dependency.as_str())
                .or_default()
                .push(task.id.as_str());
        }
    }

    let mut ready = VecDeque::new();

    for task in tasks {
        let degree = indegree.get(task.id.as_str()).copied().unwrap_or(0);

        if degree == 0 {
            ready.push_back(task.id.as_str());
        }
    }

    let mut order = Vec::with_capacity(tasks.len());

    while let Some(id) = ready.pop_front() {
        order.push(id.to_string());

        if let Some(children) = dependents.get(id) {
            for &child in children {
                let degree = indegree.get_mut(child).expect("建图时已登记所有任务");

                *degree -= 1;

                if *degree == 0 {
                    ready.push_back(child);
                }
            }
        }
    }

    if order.len() != tasks.len() {
        let remaining = tasks
            .iter()
            .filter(|task| indegree.get(task.id.as_str()).copied().unwrap_or(0) > 0)
            .map(|task| task.id.clone())
            .collect();

        return Err(GraphError::Cycle { remaining });
    }

    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TaskKind, TaskState};

    fn task(id: &str, dependencies: &[&str]) -> Task {
        Task {
            id: id.to_string(),
            kind: TaskKind::Echo,
            dependencies: dependencies
                .iter()
                .map(|dependency| dependency.to_string())
                .collect(),
            input: String::new(),
            history: vec![TaskState::Pending],
        }
    }

    #[test]
    fn returns_dependency_order() {
        let tasks = vec![
            task("fetch", &[]),
            task("parse", &["fetch"]),
            task("render", &["parse"]),
            task("audit", &["fetch"]),
        ];

        let order = topological_order(&tasks).unwrap();
        let order: Vec<&str> = order.iter().map(String::as_str).collect();

        assert_eq!(order, vec!["fetch", "parse", "audit", "render"]);
    }

    #[test]
    fn detects_cycle() {
        let tasks = vec![task("a", &["c"]), task("b", &["a"]), task("c", &["b"])];

        assert!(matches!(
            topological_order(&tasks),
            Err(GraphError::Cycle { .. })
        ));
    }

    #[test]
    fn detects_unknown_dependency() {
        let tasks = vec![task("render", &["missing"])];

        assert!(matches!(
            topological_order(&tasks),
            Err(GraphError::UnknownDependency { .. })
        ));
    }

    #[test]
    fn detects_self_dependency() {
        let tasks = vec![task("render", &["render"])];

        assert!(matches!(
            topological_order(&tasks),
            Err(GraphError::SelfDependency { .. })
        ));
    }

    #[test]
    fn detects_duplicate_dependency() {
        let tasks = vec![task("fetch", &[]), task("render", &["fetch", "fetch"])];

        assert!(matches!(
            topological_order(&tasks),
            Err(GraphError::DuplicateDependency { .. })
        ));
    }

    #[test]
    fn accepts_empty_task_list() {
        let order = topological_order(&[]).unwrap();
        assert!(order.is_empty());
    }
}
