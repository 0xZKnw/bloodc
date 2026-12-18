// Native functions keep one root for each local and each call result. A loop
// reuses the same slots. Collection happens only on entry to a Blood function,
// after its arguments are rooted and outside any Rust runtime operation.
use super::*;

#[derive(Default)]
pub(super) struct Roots {
    bases: Vec<usize>,
    bindings: Vec<usize>,
    #[cfg(unix)]
    marks: Vec<(V, usize)>,
    slots: Vec<V>,
    pub(super) free: Vec<usize>,
    next: usize,
}

impl State {
    pub(super) fn restore_bindings(&mut self, base: usize) {
        if base < self.bindings.len() {
            self.layers = self.bindings.swap_remove(base);
            self.bindings.truncate(base);
        }
    }
}
impl Roots {
    pub(super) fn active(&self) -> bool {
        !self.bases.is_empty()
    }
}
#[no_mangle]
pub extern "C" fn bc_enter(count: u32) {
    with(|s| {
        let base = s.roots.slots.len();
        s.roots.bases.push(base);
        s.roots.bindings.push(s.bindings.len());
        #[cfg(unix)]
        s.roots.marks.push((s.tasks.next, s.held.len()));
        s.roots.slots.resize(base + count as usize, 0);
    });
}

#[no_mangle]
pub extern "C" fn bc_root(slot: u32, value: V) {
    with(|s| {
        let base = *s.roots.bases.last().unwrap();
        s.roots.slots[base + slot as usize] = value;
    });
}

#[no_mangle]
pub extern "C" fn bc_leave() {
    #[cfg(unix)]
    if let Some((mark, locks)) = with(|s| s.roots.marks.pop()) {
        shared::unwind(locks);
        if with(|s| !s.tasks.jobs.is_empty()) {
            tasks::drain(mark);
        }
    }
    with(|s| {
        let mark = s.roots.bindings.pop().unwrap();
        s.restore_bindings(mark);
        let base = s.roots.bases.pop().unwrap();
        s.roots.slots.truncate(base);
    });
}

#[no_mangle]
pub extern "C" fn bc_collect() {
    with(|s| {
        if s.objs.len() - s.roots.free.len() >= s.roots.next.max(131072) {
            collect(s);
        }
    });
}

fn collect(s: &mut State) {
    s.scan = scan::Index::default();
    let mut live = vec![false; s.objs.len()];
    let mut todo = s.roots.slots.clone();
    todo.push(s.error);
    todo.extend(s.files.keys());
    todo.extend(s.boxes.values());
    todo.extend(s.layers.values());
    for scope in &s.bindings {
        todo.extend(scope.values());
    }
    #[cfg(unix)]
    {
        todo.extend(s.held.iter().map(|h| h.value));
        todo.extend(s.attrs.keys());
        todo.extend(s.sockets.keys());
        todo.extend(s.supervisor.children.keys());
        todo.extend(s.supervisor.watchers.keys());
        todo.extend(s.actions.keys());
    }
    while let Some(value) = todo.pop() {
        let Some(index) = value.checked_sub(H).and_then(|n| usize::try_from(n).ok()) else {
            continue;
        };
        if index >= live.len() || live[index] {
            continue;
        }
        live[index] = true;
        match &s.objs[index] {
            Obj::Cell(v) => todo.push(*v),
            Obj::L(items) => todo.extend(items),
            Obj::M(fields) => todo.extend(fields.values()),
            _ => {}
        }
    }
    s.roots.free.clear();
    for (i, keep) in live.into_iter().enumerate() {
        if !keep {
            s.objs[i] = Obj::Cell(0);
            s.roots.free.push(i);
        }
    }
    let count = s.objs.len() - s.roots.free.len();
    s.roots.next = count + count.max(131072);
}

#[test]
fn retains_cycles_shared_children_and_errors_until_unrooted() {
    bridge::bc_reset();
    bc_enter(1);
    let parent = obj();
    let child = list(vec![parent, string("live")]);
    set(parent, "items", new(Obj::Cell(child)));
    bc_root(0, parent);
    bc_enter(1);
    let dead = string("dead");
    bc_root(0, dead);
    let error = obj();
    raise(error);
    bc_leave();
    with(collect);
    assert_eq!(string("replacement"), dead);
    assert_eq!(text(call("index", child, 1, 0).unwrap()), "live");
    assert_eq!(bridge::bc_error(), error);
    bc_leave();
    with(|s| {
        s.error = 0;
        collect(s);
        assert_eq!(s.roots.free.len(), s.objs.len())
    });
    bridge::bc_reset();
}
