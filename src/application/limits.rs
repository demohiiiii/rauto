//! A permit spans a complete device operation, including its rollback.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

pub const DEFAULT_EXECUTION_CONCURRENCY: usize = 4;

type DeviceLocks = HashMap<(String, u16), Weak<tokio::sync::Mutex<()>>>;

pub(crate) struct Limits {
    slots: Arc<Semaphore>,
    devices: Mutex<DeviceLocks>,
}

/// Holds one device lock and one execution slot until dropped.
#[must_use]
pub struct ExecutionLease {
    _slot: OwnedSemaphorePermit,
    _device: OwnedMutexGuard<()>,
}

impl Limits {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(capacity)),
            devices: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) async fn acquire(&self, host: &str, port: u16) -> ExecutionLease {
        let device = {
            let mut devices = self.devices.lock().expect("device limits lock poisoned");
            devices.retain(|_, value| value.strong_count() > 0);
            let key = (host.trim().to_ascii_lowercase(), port);
            match devices.get(&key).and_then(Weak::upgrade) {
                Some(device) => device,
                None => {
                    let device = Arc::new(tokio::sync::Mutex::new(()));
                    devices.insert(key, Arc::downgrade(&device));
                    device
                }
            }
        };
        // Wait for a busy device before taking capacity from unrelated devices.
        let device = device.lock_owned().await;
        let slot = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .expect("execution semaphore closed");
        ExecutionLease {
            _slot: slot,
            _device: device,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn same_device_is_exclusive_and_wait_cancellation_releases_ownership() {
        let limits = Limits::new(2);
        let first = limits.acquire(" Router ", 22).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(25), limits.acquire("router", 22))
                .await
                .is_err()
        );
        let other = tokio::time::timeout(Duration::from_secs(1), limits.acquire("router", 23))
            .await
            .unwrap();
        drop(first);
        let next = tokio::time::timeout(Duration::from_secs(1), limits.acquire("router", 22))
            .await
            .unwrap();
        drop((next, other));
    }
}
