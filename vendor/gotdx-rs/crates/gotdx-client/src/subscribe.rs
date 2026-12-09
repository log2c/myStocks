//! Poll-diff subscription helper.
//!
//! Each subscription runs an independent polling loop and invokes the handler
//! only when the fetched value changes. Cancellation is cooperative (the
//! `Subscription` aborts its task on drop) and fetch errors skip one round
//! instead of terminating the loop.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::AbortHandle;

use crate::client::Client;
use crate::error::Result;

/// Go-compatible placeholder for a typed subscription source.
#[derive(Debug, Clone, Default)]
pub struct SubscribeSource;

/// Generic polling subscriber bound to one client.
pub struct Subscriber {
    client: Client,
    tasks: Arc<Mutex<Vec<AbortHandle>>>,
}

/// Handle for one subscription; dropping it stops the polling loop.
pub struct Subscription {
    handle: Option<AbortHandle>,
}

impl Subscription {
    /// Explicitly cancels the subscription.
    pub fn cancel(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Subscriber {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            tasks: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Subscribes to a typed data source.
    ///
    /// `fetch` is polled every `interval` (default 3s for zero/negative values);
    /// the first successful fetch is delivered as the baseline, then only
    /// changed values are delivered. Returning `false` from the handler cancels
    /// the subscription. This M2 implementation uses one polling task per
    /// subscription (the Go implementation can additionally merge equal keys).
    pub fn subscribe<T, F, Fut, H>(
        &self,
        interval: Duration,
        mut fetch: F,
        mut handler: H,
    ) -> Subscription
    where
        T: Clone + PartialEq + Send + 'static,
        F: FnMut() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
        H: FnMut(&T) -> bool + Send + 'static,
    {
        let client = self.client.clone();
        let interval = if interval.is_zero() {
            Duration::from_secs(3)
        } else {
            interval
        };
        let handle = tokio::spawn(async move {
            let mut last: Option<T> = None;
            loop {
                if client.is_closed() {
                    break;
                }
                if let Ok(value) = fetch().await {
                    let changed = last
                        .as_ref()
                        .map(|previous| previous != &value)
                        .unwrap_or(true);
                    if changed {
                        if !handler(&value) {
                            break;
                        }
                        last = Some(value);
                    }
                }
                tokio::time::sleep(interval).await;
            }
        });
        let abort = handle.abort_handle();
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(abort.clone());
        }
        Subscription {
            handle: Some(abort),
        }
    }

    /// Stops all subscriptions created through this subscriber.
    pub fn close(&self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.close();
    }
}

impl Client {
    /// Returns a polling subscriber bound to this client.
    pub fn subscriber(&self) -> Subscriber {
        Subscriber::new(self.clone())
    }

    /// Reports whether the client has been disconnected.
    pub fn is_closed(&self) -> bool {
        self.inner_is_closed()
    }
}
