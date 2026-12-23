//! One owner per instance. All mutually dependent workers must use the same
//! table, since its wait graph is scoped to one compilation.
use std::{
    collections::HashMap,
    hash::Hash,
    marker::PhantomData,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, ThreadId},
};

pub struct Active<K, V>(Arc<Shared<K, V>>);

impl<K, V> std::fmt::Debug for Active<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Active").finish_non_exhaustive()
    }
}

struct Shared<K, V> {
    state: Mutex<State<K, V>>,
    changed: Condvar,
}

struct State<K, V> {
    slots: HashMap<K, Slot<V>>,
    // Track keys, not just thread IDs. A completed key breaks the edge
    // immediately, even before the waiter reacquires the mutex.
    waiting: HashMap<ThreadId, K>,
}

enum Slot<V> {
    Building(ThreadId, Option<V>),
    Ready(V),
    Failed,
}

pub enum Claim<K: Clone + Eq + Hash, V> {
    Owner(Lease<K, V>),
    Ready(V),
    /// A recursive edge may use the signature, never the unfinished body.
    Recursive(Option<V>),
    Failed,
}

#[must_use = "dropping the lease fails the instance and wakes its dependents"]
pub struct Lease<K: Clone + Eq + Hash, V> {
    active: Active<K, V>,
    key: Option<K>,
    // Ownership must stay on the thread registered in the wait graph.
    thread_bound: PhantomData<MutexGuard<'static, ()>>,
}

impl<K, V> Default for Active<K, V> {
    fn default() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                slots: HashMap::new(),
                waiting: HashMap::new(),
            }),
            changed: Condvar::new(),
        }))
    }
}

impl<K, V> Clone for Active<K, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K: Clone + Eq + Hash, V: Clone> Active<K, V> {
    pub fn claim(&self, key: K) -> Claim<K, V> {
        self.acquire(key, false)
    }

    /// ELIR callers only need a stable signature. CTFE jobs require completion.
    pub(crate) fn signature(&self, key: K) -> Claim<K, V> {
        self.acquire(key, true)
    }

    fn acquire(&self, key: K, signature: bool) -> Claim<K, V> {
        let me = thread::current().id();
        let mut state = self.0.state.lock().unwrap();
        loop {
            match state.slots.get(&key) {
                None => {
                    state.slots.insert(key.clone(), Slot::Building(me, None));
                    return Claim::Owner(Lease {
                        active: self.clone(),
                        key: Some(key),
                        thread_bound: PhantomData,
                    });
                }
                Some(Slot::Ready(value)) => return Claim::Ready(value.clone()),
                Some(Slot::Failed) => return Claim::Failed,
                Some(Slot::Building(_, Some(id))) if signature => {
                    return Claim::Recursive(Some(id.clone()));
                }
                Some(Slot::Building(owner, identity)) => {
                    let mut cursor = *owner;
                    while cursor != me {
                        let Some(Slot::Building(next, _)) =
                            state.waiting.get(&cursor).and_then(|k| state.slots.get(k))
                        else {
                            break;
                        };
                        cursor = *next;
                    }
                    if cursor == me {
                        return Claim::Recursive(identity.clone());
                    }
                    state.waiting.insert(me, key.clone());
                    state = self.0.changed.wait(state).unwrap();
                    state.waiting.remove(&me);
                }
            }
        }
    }
}

impl<K: Clone + Eq + Hash, V> Lease<K, V> {
    pub fn publish(&self, value: V) {
        let mut state = self.active.0.state.lock().unwrap();
        let Some(Slot::Building(_, identity)) = state.slots.get_mut(self.key.as_ref().unwrap())
        else {
            unreachable!()
        };
        *identity = Some(value);
        self.active.0.changed.notify_all();
    }

    pub fn complete(mut self, value: V) {
        self.finish(Slot::Ready(value));
    }

    fn finish(&mut self, result: Slot<V>) {
        if let Some(key) = self.key.take() {
            let previous = self
                .active
                .0
                .state
                .lock()
                .unwrap()
                .slots
                .insert(key, result);
            self.active.0.changed.notify_all();
            drop(previous);
        }
    }
}

impl<K: Clone + Eq + Hash, V> Drop for Lease<K, V> {
    fn drop(&mut self) {
        self.finish(Slot::Failed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn caller_observes_signature_before_body_finishes() {
        let active = Active::default();
        let Claim::Owner(owner) = active.claim(1) else {
            panic!()
        };
        thread::scope(|scope| {
            let caller = scope.spawn(|| matches!(active.signature(1), Claim::Recursive(Some(7))));
            while active.0.state.lock().unwrap().waiting.is_empty() {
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
            while table.0.state.lock().unwrap().waiting.is_empty() {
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
