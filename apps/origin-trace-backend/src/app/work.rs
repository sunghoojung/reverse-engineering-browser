//! Blocking work behind the shared reader permits, with cancellation when
//! a request goes away, and the package and Binary32 operations that also
//! take a package permit or wait for a reader.

use super::{App, CancelOnDrop, PackageOperation};
use crate::{
    error::{Code, Error, Result},
    evidence_comparison, evidence_package, float32,
};
use std::sync::{Arc, atomic::AtomicBool};
use tokio::sync::OwnedSemaphorePermit;

impl App {
    pub(super) async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .io
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::new(503, "Evidence reader is unavailable"))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(|e| Error::new(500, e.to_string()))?
    }
    /// Blocking analysis with no deadline: it runs until it is done or its
    /// request goes away, when dropping this future sets the flag `work`
    /// polls, so an abandoned analysis gives its reader permit back.
    pub(super) async fn cancellable<T: Send + 'static>(
        &self,
        work: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        self.blocking(move || work(&cancelled)).await
    }
    pub(super) async fn package_operation(
        &self,
        bytes: Vec<u8>,
        operation: PackageOperation,
        admitted: Option<OwnedSemaphorePermit>,
    ) -> Result<Vec<u8>> {
        // Share the existing blocking-I/O admission pool, with a narrower package
        // cap. There is no admission or work deadline: an operation waits for
        // its permits and runs until done, and a caller that goes away sets the
        // flag the work polls, so its permits come back promptly.
        let package = match admitted {
            Some(permit) => permit,
            None => self.package_io.clone().acquire_owned().await.map_err(|_| {
                Error::new(503, "Package operations are unavailable")
                    .with_code(Code::DependencyUnavailable)
            })?,
        };
        let io = self.io.clone().acquire_owned().await.map_err(|_| {
            Error::new(503, "Package operations are unavailable")
                .with_code(Code::DependencyUnavailable)
        })?;
        let permits = (package, io);
        let events = self.options.store.clone();
        let artifacts = self.options.artifacts.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        tokio::task::spawn_blocking(move || {
            let _permits = permits;
            match operation {
                PackageOperation::Export => evidence_package::export_bytes_cancellable(
                    &bytes, &events, &artifacts, cancelled,
                ),
                PackageOperation::Compare => {
                    evidence_comparison::compare_bytes_cancellable(&bytes, cancelled)
                }
                PackageOperation::Validate => serde_json::to_vec(
                    &evidence_package::validate_bytes_cancellable(&bytes, cancelled)?,
                )
                .map_err(|_| Error::new(500, "Package validation failed")),
            }
        })
        .await
        .map_err(|_| Error::new(500, "Package validator failed"))?
    }
    /// A comparison waits for a reader with no deadline and runs over every
    /// sample, however many; a request that goes away sets the flag it
    /// polls, so its reader comes back promptly.
    pub(super) async fn float32_operation(&self, request: float32::Request) -> Result<Vec<u8>> {
        let permit = self.io.clone().acquire_owned().await.map_err(|_| {
            Error::new(503, "Float32 diagnostics unavailable")
                .with_code(Code::DependencyUnavailable)
        })?;
        let root = self.options.artifacts.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            float32::compare(&root, &request, &cancelled)
        })
        .await
        .map_err(|_| Error::new(500, "Float32 diagnostic task failed"))?
    }
}
