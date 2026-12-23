//! The request index behind its lock, which nothing outside this file can hold.
//!
//! The backend has one lock order: a reader slot (`App::blocking`) first, then
//! the request index. A read that holds a slot may wait for the index, so
//! whoever holds the index must never wait for a slot: with every slot taken by
//! reads that wait for the index, neither would go on again. Both ways in take
//! a plain closure, and a slot can only be waited for with `.await`, so work
//! under the lock cannot ask for one. `clippy.toml` refuses the call that would
//! bring the other order back, a `blocking_lock` on any other async lock.
use super::RequestIndex;
use crate::error::{Error, Result};
use std::sync::Arc;
use tokio::{sync::Mutex, time::Instant};

pub struct SharedIndex(Arc<Mutex<RequestIndex>>);

impl From<RequestIndex> for SharedIndex {
    fn from(index: RequestIndex) -> Self {
        Self(Arc::new(Mutex::new(index)))
    }
}

impl SharedIndex {
    /// Of a store without a folder of artifacts.
    #[cfg(test)]
    pub fn new(store: &std::path::Path) -> Self {
        RequestIndex::new(store).into()
    }

    /// Runs `work` on the index from a blocking thread, which may hold a
    /// reader slot. It must not call this again: the lock is not reentrant.
    #[allow(clippy::disallowed_methods)]
    pub fn with<T>(&self, work: impl FnOnce(&mut RequestIndex) -> T) -> T {
        work(&mut self.0.blocking_lock())
    }

    /// Runs `work` on the index on a blocking thread, once its turn comes. It
    /// takes no reader slot, before or after: the lock admits one at a time,
    /// and a caller waiting for it occupies neither a slot nor a thread.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut RequestIndex) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let index = self.0.clone().lock_owned().await;
        Self::on_thread(index, work).await
    }

    /// [`Self::run`], or None once `deadline` passes before its turn comes.
    pub async fn run_by<T: Send + 'static>(
        &self,
        deadline: Instant,
        work: impl FnOnce(&mut RequestIndex) -> Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        match tokio::time::timeout_at(deadline, self.0.clone().lock_owned()).await {
            Ok(index) => Self::on_thread(index, work).await.map(Some),
            Err(_) => Ok(None),
        }
    }

    async fn on_thread<T: Send + 'static>(
        mut index: tokio::sync::OwnedMutexGuard<RequestIndex>,
        work: impl FnOnce(&mut RequestIndex) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::task::spawn_blocking(move || work(&mut index))
            .await
            .map_err(|error| Error::new(500, error.to_string()))?
    }

    /// What `peek` reads of the index as it stands, or None while it is busy.
    pub fn now<T>(&self, peek: impl FnOnce(&RequestIndex) -> T) -> Option<T> {
        self.0.try_lock().ok().map(|index| peek(&index))
    }
}
