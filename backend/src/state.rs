use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::push::Push;
use crate::scheduler::Scheduler;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub data_dir: PathBuf,
    pub scheduler: Arc<Scheduler>,
    pub push: Arc<Push>,
    sync_locks: Arc<Mutex<HashMap<i64, Arc<Mutex<()>>>>>,
}

impl AppState {
    pub fn new(db: SqlitePool, data_dir: PathBuf, push: Push) -> Self {
        Self {
            db,
            data_dir,
            scheduler: Arc::new(Scheduler::new()),
            push: Arc::new(push),
            sync_locks: Default::default(),
        }
    }

    pub async fn sync_lock(&self, user_id: i64) -> Arc<Mutex<()>> {
        self.sync_locks
            .lock()
            .await
            .entry(user_id)
            .or_default()
            .clone()
    }
}
