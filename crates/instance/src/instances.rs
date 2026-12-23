//! Shared arbitration for concurrent instance requests.
use crate::active::{Active, Claim, Lease};
use std::{
    hash::Hash,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Debug, Clone)]
pub struct Workers<K, V> {
    checkpoint: usize,
    active: Active<K, V>,
    retry: Arc<AtomicBool>,
}
pub enum Request<K: Clone + Eq + Hash, V> {
    Build(Option<Lease<K, V>>),
    Use(V),
    Failed,
}
impl<K: Clone + Eq + Hash, V: Clone> Workers<K, V> {
    pub fn new(checkpoint: usize) -> Self {
        Self {
            checkpoint,
            active: Default::default(),
            retry: Default::default(),
        }
    }
    pub fn retry_from(&self) -> Option<usize> {
        self.retry
            .load(Ordering::Relaxed)
            .then_some(self.checkpoint)
    }
    pub fn request_retry(&self) {
        self.retry.store(true, Ordering::Relaxed);
    }
    pub fn request(&self, key: K) -> Request<K, V> {
        match self.active.signature(key) {
            Claim::Owner(lease) => Request::Build(Some(lease)),
            Claim::Ready(index) | Claim::Recursive(Some(index)) => Request::Use(index),
            Claim::Recursive(None) => {
                // A cycle reached an unpublished layout. Discard this round
                // and let the single resolution chain diagnose the exact edge.
                self.request_retry();
                Request::Failed
            }
            Claim::Failed => Request::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpublished_cycle_requests_retry_for_the_entire_round() {
        let workers = Workers::<_, usize>::new(17);
        let peer = workers.clone();
        let Request::Build(Some(_owner)) = workers.request("layout") else {
            panic!()
        };
        assert_eq!(workers.retry_from(), None);
        assert!(matches!(peer.request("layout"), Request::Failed));
        assert_eq!(workers.retry_from(), Some(17));
    }

    #[test]
    fn published_instance_is_reused_without_retry() {
        let workers = Workers::new(17);
        let Request::Build(Some(owner)) = workers.request("method") else {
            panic!()
        };
        owner.publish(42);
        assert!(matches!(workers.request("method"), Request::Use(42)));
        owner.complete(42);
        assert!(matches!(workers.request("method"), Request::Use(42)));
        assert_eq!(workers.retry_from(), None);
    }

    #[test]
    fn abandoned_instance_is_a_failure_without_retry() {
        let workers = Workers::<_, usize>::new(17);
        let Request::Build(Some(owner)) = workers.request("method") else {
            panic!()
        };
        drop(owner);
        assert!(matches!(workers.request("method"), Request::Failed));
        assert_eq!(workers.retry_from(), None);
    }
}
