// A worker owns an independent arena. A mutex passes the protected graph,
// never a pointer or a heap index from another worker, to the next owner.
use super::*;
use graph::Graph;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Debug, Default)]
pub(super) struct Shared {
    data: Mutex<Option<Graph>>,
    ready: Condvar,
}

pub(super) struct Held {
    shared: Arc<Shared>,
    pub(super) value: V,
}

impl Shared {
    fn publish(&self, value: V) {
        let data = Graph::capture(vec![value]);
        *self.data.lock().unwrap() = Some(data);
        self.ready.notify_one();
    }
}

pub(super) fn create(value: V) -> V {
    let shared = Arc::new(Shared::default());
    shared.publish(value);
    new(Obj::Shared(shared))
}

fn handle(cell: V) -> io::Result<Arc<Shared>> {
    access(cell, |o| {
        if let Obj::Shared(lock) = o {
            Some(lock.clone())
        } else {
            None
        }
    })
    .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

pub(super) fn acquire(cell: V) -> io::Result<V> {
    let shared = handle(cell)?;
    if with(|s| {
        s.held
            .iter()
            .any(|entry| Arc::ptr_eq(&entry.shared, &shared))
    }) {
        return Err(io::Error::other("recursive mutex acquisition"));
    }
    let data = {
        let guard = shared.data.lock().unwrap();
        shared
            .ready
            .wait_while(guard, |g| g.is_none())
            .unwrap()
            .take()
            .unwrap()
    };
    let value = data.install()[0];
    with(|s| s.held.push(Held { shared, value }));
    Ok(value)
}

pub(super) fn release(cell: V, value: V) -> io::Result<V> {
    let shared = handle(cell)?;
    if !with(|s| {
        s.held
            .last()
            .is_some_and(|entry| Arc::ptr_eq(&entry.shared, &shared))
    }) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    with(|s| s.held.pop());
    shared.publish(value);
    Ok(0)
}

// A return or a propagated error may have skipped the normal unlock.
pub(super) fn unwind(mark: usize) {
    while let Some(entry) = with(|s| (s.held.len() > mark).then(|| s.held.pop().unwrap())) {
        entry.shared.publish(entry.value);
    }
}

#[test]
fn copied_handle_keeps_identity_and_unwinds_on_error() {
    let cell = create(7);
    let alias = Graph::capture(vec![cell]).install()[0];
    let other = create(3);
    assert_eq!(acquire(cell).unwrap(), 7);
    assert!(acquire(alias).is_err());
    assert!(release(other, 9).is_err());
    unwind(0);
    assert_eq!(acquire(alias).unwrap(), 7);
    release(alias, 8).unwrap();
    assert_eq!(acquire(cell).unwrap(), 8);
    release(cell, 9).unwrap();
}
