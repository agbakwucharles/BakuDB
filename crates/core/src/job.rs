//! Long operations with progress and cancellation.

use crate::{
    adapter::Cancel,
    error::{Error, Result},
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

type Progress = dyn Fn(u64, Option<u64>, &str) + Send + Sync;

#[derive(Clone)]
pub struct Job {
    pub stop: CancellationToken,
    /// Amount done, the total if it is known, and a short text
    progress: Arc<Progress>,
}

impl Job {
    pub fn new(progress: impl Fn(u64, Option<u64>, &str) + Send + Sync + 'static) -> Self {
        Self { stop: CancellationToken::new(), progress: Arc::new(progress) }
    }
    pub fn quiet() -> Self {
        Self::new(|_, _, _| ())
    }
    pub fn report(&self, done: u64, total: Option<u64>, text: &str) {
        (self.progress)(done, total, text);
    }
    pub fn check(&self) -> Result<()> {
        if self.stop.is_cancelled() { Err(Error::cancelled()) } else { Ok(()) }
    }
    /// Waits for a statement and interrupts it when the job is cancelled.
    pub async fn guard<R>(&self, cancel: Arc<dyn Cancel>, work: impl Future<Output = Result<R>>) -> Result<R> {
        tokio::pin!(work);
        let mut asked = false;
        loop {
            tokio::select! {
                r = &mut work => return if asked { Err(Error::cancelled()) } else { r },
                () = self.stop.cancelled(), if !asked => {
                    asked = true;
                    let _ = cancel.cancel().await;
                }
            }
        }
    }
}
