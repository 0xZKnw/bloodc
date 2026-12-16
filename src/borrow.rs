// A location is a lexical storage slot followed by field or index projections.
// Unknown indices can alias each other and every constant index.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Place {
    pub slot: String,
    path: Vec<Option<String>>,
}

fn overlaps<T: Eq>(a: &[Option<T>], b: &[Option<T>]) -> bool {
    a.iter().zip(b).all(|(x, y)| match (x, y) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    })
}

impl Place {
    fn overlaps(&self, other: &Self) -> bool {
        self.slot == other.slot && overlaps(&self.path, &other.path)
    }
    pub fn borrow(self, mutable: bool, loans: &mut Vec<(Self, bool)>) -> R<()> {
        for (prior, exclusive) in loans.iter() {
            if (*exclusive || mutable) && prior.overlaps(&self) {
                let reason = if *exclusive && mutable {
                    "multiple mutable arguments"
                } else {
                    "shared and mutable arguments"
                };
                return Err(format!("{reason} refer to {}", self.slot));
            }
        }
        loans.push((self, mutable));
        Ok(())
    }
}

impl P {
    pub fn is_copy(&self, v: &str) -> bool {
        if self.store.get(v).is_some_and(|(op, _, _)| op == "set") {
            return true;
        }
        self.types.get(v).is_some_and(|ty| {
            self.copy_types.contains(ty)
                || self.copy_types.contains(&format!("{}.{ty}", self.scope))
                || Scalar::parse(ty).is_some_and(|s| s != Scalar::Str)
        })
    }
    pub fn place(&self, value: &str) -> Option<Place> {
        let mut path = vec![];
        let mut v = value;
        while let Some((op, parent, index)) = self.store.get(v) {
            match op.as_str() {
                "var" => {
                    path.reverse();
                    return Some(Place {
                        slot: self.frame.names.get(parent).unwrap_or(parent).clone(),
                        path,
                    });
                }
                "assign" => path.push(index.parse::<u64>().ok().map(|n| format!("[{n}]"))),
                "set" => path.push(Some("len".into())),
                _ => path.push(Some(op.strip_prefix("set.")?.into())),
            }
            v = parent;
        }
        None
    }
    pub fn borrowed_place(&self, v: &str) -> Option<Place> {
        let mut place = self.place(v)?;
        if let Some(origin) = self.frame.origins.get(&place.slot) {
            let mut root = origin.clone();
            root.path.append(&mut place.path);
            return Some(root);
        }
        Some(place)
    }
    pub fn alias_origin(&self, start: usize, value: &str) -> Option<Place> {
        if self.t[start].0 == "move" || self.is_copy(value) {
            None
        } else {
            self.borrowed_place(value)
        }
    }
    pub fn reinitialize(&mut self, v: &str, origin: Option<Place>) {
        if let Some(place) = self.place(v) {
            if place.path.is_empty() {
                if let Some(root) = origin {
                    self.frame.origins.insert(place.slot.clone(), root);
                } else {
                    self.frame.origins.remove(&place.slot);
                }
            }
            self.frame
                .moved
                .retain(|p| p.slot != place.slot || !p.path.starts_with(&place.path));
        }
    }
    pub fn join_moves(&mut self, other: Vec<Place>) {
        for place in other {
            if !self.frame.moved.contains(&place) {
                self.frame.moved.push(place);
            }
        }
    }
    pub fn use_place(&mut self, v: &str, moving: bool) -> R<()> {
        if self.frame.moved.is_empty() && !moving {
            return Ok(());
        }
        let Some(place) = self.place(v) else {
            return Ok(());
        };
        if self.at(0) == "=" {
            // The assignment takes effect only after its RHS has been checked.
            return Ok(());
        } else if self.frame.moved.iter().any(|p| p.overlaps(&place)) {
            return Err(format!("use after move of {}", place.slot));
        } else if moving && !self.is_copy(v) {
            self.frame.moved.push(place);
        }
        Ok(())
    }
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(5)]
fn overlap_properties() {
    let a: [Option<u8>; 3] = kani::any();
    let b: [Option<u8>; 3] = kani::any();
    let n: usize = kani::any();
    let m: usize = kani::any();
    kani::assume(n <= 3 && m <= 3);
    let x = &a[..n];
    let y = &b[..m];
    assert!(overlaps(x, x) && overlaps(x, &a));
    assert_eq!(overlaps(x, y), overlaps(y, x));
    let mut disjoint = false;
    for i in 0..3 {
        if i < n && i < m && a[i].is_some() && b[i].is_some() && a[i] != b[i] {
            disjoint = true;
        }
    }
    assert_eq!(overlaps(x, y), !disjoint);
    kani::cover!(n == 0 && m == 3 && overlaps(x, y));
    kani::cover!(n == 3 && m == 3 && !overlaps(x, y));
}
