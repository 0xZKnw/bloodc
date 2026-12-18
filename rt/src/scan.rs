// Negative membership test for repeated scans of an append-only record list.
// The index never owns arena references. Any mutable borrow of a watched
// object (except a tail push) or a collection discards it.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Index {
    list: V,
    field: String,
    indexed: usize,
    keys: HashSet<V>,
    watched: Watches,
}

#[derive(Default)]
struct Watches(Vec<bool>);
impl Watches {
    fn record(&mut self, slot: usize) {
        if slot >= self.0.len() {
            self.0.resize(slot + 1, false);
        }
        self.0[slot] = true;
    }

    fn contains(&self, slot: usize) -> bool {
        self.0.get(slot) == Some(&true)
    }
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(9)]
fn watched_aliases() {
    let list: usize = kani::any();
    let row: usize = kani::any();
    let write: usize = kani::any();
    kani::assume(list < 4 && row < 4);
    let mut watched = Watches::default();
    watched.record(list);
    watched.record(row);
    assert_eq!(watched.contains(write), write == list || write == row);
    kani::cover!(write == row && row < list);
    kani::cover!(write == list && row > list);
    kani::cover!(!watched.contains(write));
}

impl Index {
    pub fn invalidate(&mut self, slot: usize) {
        if self.watched.contains(slot) {
            *self = Self::default();
        }
    }

    fn absent(&mut self, objects: &[Obj], list: V, field: &str, key: V, end: V) -> bool {
        if list < H || list == NONE || key >= H || end < 64 || end > u32::MAX as V {
            return false;
        }
        let slot = (list - H) as usize;
        let Some(Obj::L(items)) = objects.get(slot) else {
            return false;
        };
        if end > items.len() as V {
            return false;
        }
        if self.list != list || self.field != field {
            *self = Self {
                list,
                field: field.to_owned(),
                ..Self::default()
            };
            self.watched.record(slot);
        }
        // Only index the prefix covered by the loop. A key cached beyond a
        // shorter bound can only cause a fallback to the ordinary loop.
        while self.indexed < end as usize {
            let item = items[self.indexed];
            if item < H || item == NONE {
                return false;
            }
            let row = (item - H) as usize;
            let Some(Obj::M(fields)) = objects.get(row) else {
                return false;
            };
            let Some(&value) = fields.get(field) else {
                return false;
            };
            if value >= H {
                return false;
            }
            self.watched.record(row);
            self.keys.insert(value);
            self.indexed += 1;
        }
        !self.keys.contains(&key)
    }
}

pub(super) fn absent(list: V, field: &str, key: V, end: V) -> V {
    with(|s| s.scan.absent(&s.objs, list, field, key, end) as V)
}

#[test]
fn cached_misses_follow_mutations_and_shared_rows() {
    let rows = list(vec![]);
    let row = set(obj(), "id", 1);
    for _ in 0..64 {
        push(rows, row);
    }
    assert_eq!(absent(rows, "id", 2, 63), 0);
    assert_eq!(absent(rows, "id", 2, 65), 0);
    assert_eq!(absent(rows, "id", 2, 64), 1);
    assert_eq!(absent(rows, "id", 1, 64), 0);
    let alias = call("index", rows, 3, 0).unwrap();
    set(alias, "id", 2);
    assert_eq!(absent(rows, "id", 2, 64), 0);
    assert_eq!(absent(rows, "id", 1, 64), 1);
    push(rows, set(obj(), "id", 1));
    assert_eq!(absent(rows, "id", 1, 65), 0);
    assert_eq!(absent(rows, "id", 3, 65), 1);
    call("assign", rows, 0, set(obj(), "id", 3)).unwrap();
    assert_eq!(absent(rows, "id", 3, 65), 0);
    assert_eq!(absent(rows, "missing", 4, 65), 0);
    assert_eq!(absent(rows, "id", string("3"), 65), 0);
    set(row, "id", string("val"));
    assert_eq!(absent(rows, "id", 7, 65), 0);
}
