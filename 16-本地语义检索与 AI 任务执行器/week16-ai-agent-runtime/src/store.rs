use crate::graph::TaskSpec;
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Pending,
    Running,
    Succeeded,
    Failed,
}

impl TaskState {
    fn parse(text: &str) -> Result<Self, StoreError> {
        match text {
            "Pending" => Ok(Self::Pending),
            "Running" => Ok(Self::Running),
            "Succeeded" => Ok(Self::Succeeded),
            "Failed" => Ok(Self::Failed),
            other => Err(StoreError::InvalidState(other.to_owned())),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TaskRecord {
    pub spec: TaskSpec,
    pub state: TaskState,
    pub result: Option<String>,
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("任务 {0} 已存在，但定义不同")]
    Conflict(String),

    #[error("数据库任务状态无效：{0}")]
    InvalidState(String),

    #[error(transparent)]
    Database(#[from] rusqlite::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub struct Store {
    connection: Connection,
}

struct RawRecord {
    id: String,
    query: String,
    dependencies: String,
    state: String,
    result: Option<String>,
}

impl Store {
    pub fn open(path: &std::path::Path) -> Result<Self, StoreError> {
        let connection = Connection::open(path)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                query TEXT NOT NULL,
                dependencies TEXT NOT NULL,
                state TEXT NOT NULL CHECK(state IN ('Pending','Running','Succeeded','Failed')),
                result TEXT
            );",
        )?;
        Ok(Self { connection })
    }

    fn decode(raw: RawRecord) -> Result<TaskRecord, StoreError> {
        Ok(TaskRecord {
            spec: TaskSpec {
                id: raw.id,
                query: raw.query,
                dependencies: serde_json::from_str(&raw.dependencies)?,
            },
            state: TaskState::parse(&raw.state)?,
            result: raw.result,
        })
    }

    fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRecord> {
        Ok(RawRecord {
            id: row.get(0)?,
            query: row.get(1)?,
            dependencies: row.get(2)?,
            state: row.get(3)?,
            result: row.get(4)?,
        })
    }

    pub fn submit(&self, spec: &TaskSpec) -> Result<(), StoreError> {
        let dependencies = serde_json::to_string(&spec.dependencies)?;
        self.connection.execute(
            "INSERT OR IGNORE INTO tasks(id,query,dependencies,state,result)
             VALUES(?1,?2,?3,'Pending',NULL)",
            params![&spec.id, &spec.query, dependencies],
        )?;

        if let Some(existing) = self.load(&spec.id)?
            && existing.spec != *spec
        {
            return Err(StoreError::Conflict(spec.id.clone()));
        }

        Ok(())
    }

    pub fn load(&self, id: &str) -> Result<Option<TaskRecord>, StoreError> {
        self.connection
            .query_row(
                "SELECT id,query,dependencies,state,result FROM tasks WHERE id=?1",
                params![id],
                Self::read_row,
            )
            .optional()?
            .map(Self::decode)
            .transpose()
    }

    pub fn list(&self) -> Result<Vec<TaskRecord>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT id,query,dependencies,state,result FROM tasks ORDER BY id")?;
        let rows = statement.query_map([], Self::read_row)?;
        let mut records = Vec::new();

        for row in rows {
            records.push(Self::decode(row?)?);
        }
        Ok(records)
    }

    pub fn claim(&mut self, id: &str) -> Result<bool, StoreError> {
        // 事务内的条件 UPDATE 同时完成状态检查和认领。
        let transaction = self.connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE tasks SET state='Running',result=NULL WHERE id=?1 AND state='Pending'",
            params![id],
        )?;
        transaction.commit()?;
        Ok(changed == 1)
    }

    pub fn complete(&self, id: &str, result: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE tasks SET state='Succeeded',result=?2 WHERE id=?1 AND state='Running'",
            params![id, result],
        )?;
        Ok(())
    }

    pub fn fail(&self, id: &str, message: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE tasks SET state='Failed',result=?2 WHERE id=?1 AND state='Running'",
            params![id, message],
        )?;
        Ok(())
    }

    pub fn recover_running(&self) -> Result<usize, StoreError> {
        Ok(self
            .connection
            .execute("UPDATE tasks SET state='Pending' WHERE state='Running'", [])?)
    }
}
