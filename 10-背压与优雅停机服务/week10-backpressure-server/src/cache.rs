use crate::model::Task;
use crate::store::{StoreError, TaskStore};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

pub struct LruCache {
    capacity: usize,
    tasks: HashMap<String, Task>,
    order: VecDeque<String>,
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

    fn touch(&mut self, id: &str) {
        if let Some(position) = self.order.iter().position(|cached_id| cached_id == id) {
            let _ = self.order.remove(position);
        }

        self.order.push_back(id.to_string());
    }

    pub fn get(&mut self, id: &str) -> Option<&Task> {
        if !self.tasks.contains_key(id) {
            self.stats.misses += 1;
            return None;
        }

        self.touch(id);
        self.stats.hits += 1;
        self.tasks.get(id)
    }

    pub fn put(&mut self, task: Task) {
        if self.capacity == 0 {
            return;
        }

        let id = task.id.clone();

        if self.tasks.contains_key(&id) {
            let _ = self.tasks.insert(id.clone(), task);
            self.touch(&id);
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

    #[allow(dead_code)]
    pub fn invalidate(&mut self, id: &str) {
        if self.tasks.remove(id).is_some() {
            let position = self
                .order
                .iter()
                .position(|cached_id| cached_id == id)
                .expect("Map 中的键必须在顺序队列中出现一次");

            let _ = self.order.remove(position);
        }
    }
}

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

    pub fn get(&mut self, id: &str) -> Result<Option<Task>, StoreError> {
        if let Some(task) = self.cache.get(id) {
            return Ok(Some(task.clone()));
        }

        let task = match self.store.get(id)? {
            Some(task) => task.clone(),
            None => return Ok(None),
        };

        // 缓存一份，调用方持有一份，两者互不借用。
        self.cache.put(task.clone());
        Ok(Some(task))
    }

    #[allow(dead_code)]
    pub fn insert(&mut self, task: Task) -> Result<(), StoreError> {
        self.store.insert(task.clone())?;
        self.cache.put(task);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn update(&mut self, task: Task) -> Result<(), StoreError> {
        self.store.update(task.clone())?;
        self.cache.put(task);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn remove(&mut self, id: &str) -> Result<Task, StoreError> {
        let removed = self.store.remove(id)?;
        self.cache.invalidate(id);
        Ok(removed)
    }
}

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

    #[test]
    fn zero_capacity_disables_storage() {
        let mut cache = LruCache::new(0);
        cache.put(task("alpha"));

        assert!(cache.is_empty());
        assert!(cache.get("alpha").is_none());
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().evictions, 0);
    }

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
}
