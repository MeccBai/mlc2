//! One owner per instance. Mutually dependent workers share a wait graph.
use std::{
    collections::{HashMap, hash_map::Entry},
    hash::Hash,
    marker::PhantomData,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    thread::{self, ThreadId},
};

pub struct Active<K, V>(Arc<Shared<K, V>>);

impl<K, V> std::fmt::Debug for Active<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Active").finish_non_exhaustive()
    }
}

struct Shared<K, V> {
    // Append only for the entire round. Arc is the stable slot handle, even
    // when the key directory grows. Never acquire both locks together.
    slots: Mutex<HashMap<K, Arc<Slot<V>>>>,
    waiting: Mutex<HashMap<ThreadId, Wait<V>>>,
}

struct Slot<V> {
    owner: ThreadId,
    signature: OnceLock<V>,
    outcome: OnceLock<Result<V, ()>>,
    changed: Condvar,
}

#[derive(Clone, Copy)]
enum Need {
    Signature,
    Body,
}

struct Wait<V> {
    slot: Arc<Slot<V>>,
    need: Need,
}

impl<V> Slot<V> {
    fn new(owner: ThreadId) -> Self {
        Self {
            owner,
            signature: OnceLock::new(),
            outcome: OnceLock::new(),
            changed: Condvar::new(),
        }
    }

    // Terminal failure supersedes any earlier provisional signature.
    fn read<K>(&self, need: Need) -> Option<Claim<K, V>>
    where
        V: Clone,
    {
        match self.outcome.get() {
            Some(Ok(value)) => Some(Claim::Ready(value.clone())),
            Some(Err(())) => Some(Claim::Failed),
            None if matches!(need, Need::Signature) => self
                .signature
                .get()
                .cloned()
                .map(|v| Claim::Recursive(Some(v))),
            None => None,
        }
    }
}

impl<V> Wait<V> {
    // A publication cuts this edge immediately, before the worker wakes up.
    fn blocked_on(&self) -> Option<ThreadId> {
        let ready = self.slot.outcome.get().is_some()
            || (matches!(self.need, Need::Signature) && self.slot.signature.get().is_some());
        (!ready).then_some(self.slot.owner)
    }
}

pub enum Claim<K, V> {
    Owner(Lease<K, V>),
    Ready(V),
    /// A recursive edge may use the signature, never the unfinished body.
    Recursive(Option<V>),
    Failed,
}

#[must_use = "dropping the lease fails the instance and wakes its dependents"]
pub struct Lease<K, V> {
    active: Active<K, V>,
    slot: Arc<Slot<V>>,
    // Ownership must stay on the thread registered in the wait graph.
    thread_bound: PhantomData<MutexGuard<'static, ()>>,
}

impl<K, V> Default for Active<K, V> {
    fn default() -> Self {
        Self(Arc::new(Shared {
            slots: Mutex::default(),
            waiting: Mutex::default(),
        }))
    }
}

impl<K, V> Clone for Active<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K: Eq + Hash, V: Clone> Active<K, V> {
    pub fn claim(&self, key: K) -> Claim<K, V> {
        self.acquire(key, Need::Body)
    }

    /// ELIR callers only need a stable signature. CTFE jobs require completion.
    pub(crate) fn signature(&self, key: K) -> Claim<K, V> {
        self.acquire(key, Need::Signature)
    }

    fn acquire(&self, key: K, need: Need) -> Claim<K, V> {
        let me = thread::current().id();
        let slot = match self.0.slots.lock().unwrap().entry(key) {
            Entry::Vacant(entry) => {
                return Claim::Owner(Lease {
                    active: self.clone(),
                    slot: entry.insert(Arc::new(Slot::new(me))).clone(),
                    thread_bound: PhantomData,
                });
            }
            Entry::Occupied(entry) => entry.get().clone(),
        };
        if let Some(claim) = slot.read(need) {
            return claim;
        }
        let mut graph = self.0.waiting.lock().unwrap();
        loop {
            if let Some(claim) = slot.read(need) {
                return claim;
            }
            let mut cursor = slot.owner;
            while cursor != me {
                let Some(next) = graph.get(&cursor).and_then(Wait::blocked_on) else {
                    break;
                };
                cursor = next;
            }
            if cursor == me {
                return Claim::Recursive(slot.signature.get().cloned());
            }
            graph.insert(
                me,
                Wait {
                    slot: slot.clone(),
                    need,
                },
            );
            graph = slot.changed.wait(graph).unwrap();
            graph.remove(&me);
        }
    }
}

impl<K, V> Lease<K, V> {
    pub fn publish(&self, value: V) {
        assert!(
            self.slot.signature.set(value).is_ok(),
            "instance signature published twice"
        );
        self.wake();
    }

    pub fn complete(self, value: V) {
        assert!(self.slot.outcome.set(Ok(value)).is_ok());
        self.wake();
    }

    fn wake(&self) {
        // Synchronize with registration so a worker between read and wait
        // cannot miss this notification. Readers of a ready slot never lock.
        let _graph = self.active.0.waiting.lock().unwrap();
        self.slot.changed.notify_all();
    }
}

impl<K, V> Drop for Lease<K, V> {
    fn drop(&mut self) {
        if self.slot.outcome.set(Err(())).is_ok() {
            self.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_slot_survives_growth_and_reads_without_either_lock() {
        let table = Active::default();
        let Claim::Owner(owner) = table.claim(0) else {
            panic!()
        };
        let slot = owner.slot.clone();
        owner.publish(42);
        for key in 1..512 {
            let Claim::Owner(other) = table.claim(key) else {
                panic!()
            };
            other.complete(key);
        }
        {
            let directory = table.0.slots.lock().unwrap();
            let _graph = table.0.waiting.lock().unwrap();
            assert!(Arc::ptr_eq(&directory[&0], &slot));
            assert!(matches!(
                slot.read::<i32>(Need::Signature),
                Some(Claim::Recursive(Some(42)))
            ));
            assert!(slot.read::<i32>(Need::Body).is_none());
        }
        owner.complete(42);
        let _graph = table.0.waiting.lock().unwrap();
        assert!(matches!(table.claim(0), Claim::Ready(42)));
    }

    #[test]
    fn signature_wait_edges_expire_before_body_edges() {
        let slot = Arc::new(Slot::new(thread::current().id()));
        let signature = Wait {
            slot: slot.clone(),
            need: Need::Signature,
        };
        let body = Wait {
            slot: slot.clone(),
            need: Need::Body,
        };
        slot.signature.set(42).unwrap();
        assert_eq!(signature.blocked_on(), None);
        assert_eq!(body.blocked_on(), Some(slot.owner));
        slot.outcome.set(Err(())).unwrap();
        assert_eq!(body.blocked_on(), None);
        assert!(matches!(
            slot.read::<i32>(Need::Signature),
            Some(Claim::Failed)
        ));
    }

    #[test]
    fn caller_observes_signature_before_body_finishes() {
        let active = Active::default();
        let Claim::Owner(owner) = active.claim(1) else {
            panic!()
        };
        thread::scope(|scope| {
            let caller = scope.spawn(|| matches!(active.signature(1), Claim::Recursive(Some(7))));
            while active.0.waiting.lock().unwrap().is_empty() {
                thread::yield_now();
            }
            owner.publish(7);
            assert!(caller.join().unwrap());
            owner.complete(7);
        });
    }
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn recursive_claim_sees_only_published_identity() {
        let table = Active::default();
        let Claim::Owner(owner) = table.claim(1) else {
            panic!()
        };
        assert!(matches!(table.claim(1), Claim::Recursive(None)));
        owner.publish(42);
        assert!(matches!(table.claim(1), Claim::Recursive(Some(42))));
        owner.complete(42);
        assert!(matches!(table.claim(1), Claim::Ready(42)));
    }

    #[test]
    fn competing_workers_compile_once() {
        let table = Active::default();
        let barrier = Barrier::new(8);
        let count = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    match table.claim(1) {
                        Claim::Owner(owner) => {
                            count.fetch_add(1, Ordering::Relaxed);
                            owner.complete(42);
                        }
                        Claim::Ready(42) => (),
                        _ => panic!(),
                    }
                });
            }
        });
        assert_eq!(count.into_inner(), 1);
    }

    #[test]
    fn cross_worker_cycle_uses_one_recursive_edge() {
        let table = Active::default();
        let barrier = Barrier::new(3);
        let count = AtomicUsize::new(0);
        thread::scope(|scope| {
            for i in 0..3 {
                let (table, barrier, count) = (table.clone(), &barrier, &count);
                scope.spawn(move || {
                    let Claim::Owner(owner) = table.claim(i) else {
                        panic!()
                    };
                    owner.publish(i);
                    barrier.wait();
                    let dep = (i + 1) % 3;
                    match table.claim(dep) {
                        Claim::Ready(v) if v == dep => (),
                        Claim::Recursive(Some(v)) if v == dep => {
                            count.fetch_add(1, Ordering::Relaxed);
                        }
                        _ => panic!(),
                    }
                    owner.complete(i);
                });
            }
        });
        assert_eq!(count.into_inner(), 1);
    }

    #[test]
    fn unwind_after_publication_wakes_waiter_and_records_failure() {
        let table = Active::default();
        let Claim::Owner(owner) = table.claim(1) else {
            panic!()
        };
        owner.publish(42);
        thread::scope(|scope| {
            scope.spawn(|| assert!(matches!(table.claim(1), Claim::Failed)));
            while table.0.waiting.lock().unwrap().is_empty() {
                thread::yield_now();
            }
            assert!(
                std::panic::catch_unwind(move || {
                    let _lease = owner;
                    panic!("failed instance")
                })
                .is_err()
            );
        });
        assert!(matches!(table.claim(1), Claim::Failed));
    }
}
