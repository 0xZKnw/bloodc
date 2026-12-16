// Copy reachable objects iteratively. Preserve sharing and cycles within the
// copy. Runtime handles (open files, task handles) have thread-local owners.
use super::*;

fn edges(o: &mut Obj, mut visit: impl FnMut(&mut V)) {
    match o {
        Obj::Cell(value) => visit(value),
        Obj::L(items) => items.iter_mut().for_each(visit),
        Obj::M(fields) => fields.values_mut().for_each(visit),
        _ => {}
    }
}

#[derive(Default, Debug)]
pub(super) struct Graph {
    objects: Vec<Obj>,
    roots: Vec<V>,
}

impl Graph {
    pub(super) fn capture(mut roots: Vec<V>) -> Self {
        with(|s| {
            let mut ids = Map::new();
            let mut queue = vec![];
            let mut objects = vec![];
            let relocate = |v: &mut V, queue: &mut Vec<V>, ids: &mut Map<V, V>| {
                if *v >= H && *v != NONE {
                    *v = *ids.entry(*v).or_insert_with(|| {
                        queue.push(*v);
                        H + queue.len() as V - 1
                    })
                }
            };
            for v in &mut roots {
                relocate(v, &mut queue, &mut ids)
            }
            while objects.len() < queue.len() {
                let id = queue[objects.len()];
                let mut o = s.objs[(id - H) as usize].clone();
                edges(&mut o, |v| relocate(v, &mut queue, &mut ids));
                objects.push(o);
            }
            Self { objects, roots }
        })
    }

    pub(super) fn install(mut self) -> Vec<V> {
        let ids: Vec<_> = (0..self.objects.len()).map(|_| new(Obj::Cell(0))).collect();
        let relocate = |v: &mut V| {
            if *v >= H && *v != NONE {
                *v = ids[(*v - H) as usize]
            }
        };
        for (mut o, id) in self.objects.into_iter().zip(&ids) {
            edges(&mut o, relocate);
            access(*id, |x| *x = o);
        }
        self.roots.iter_mut().for_each(relocate);
        self.roots
    }
}

pub(super) fn duplicate(v: V) -> V {
    if v < H || v == NONE {
        return v;
    }
    if let Some(copy) = access(v, |o| match o {
        // Native spawn actions and attributes carry an opaque owner ID.
        Obj::M(fields) if fields.contains_key("@handle") => Some(o.clone()),
        Obj::L(_) | Obj::M(_) => None,
        _ => Some(o.clone()),
    }) {
        return new(copy);
    }
    Graph::capture(vec![v]).install()[0]
}

#[test]
fn copies_shared_subgraphs_and_cycles() {
    let root = obj();
    let child = list(vec![root]);
    set(root, "a", child);
    set(root, "b", child);
    let cloned = duplicate(root);
    let copy = get(cloned, "a");
    assert_ne!(copy, child);
    assert_eq!(get(cloned, "b"), copy);
    assert_eq!(call("index", copy, 0, NONE).unwrap(), cloned);
    push(copy, 42);
    assert_eq!(len(child), 1);
}
