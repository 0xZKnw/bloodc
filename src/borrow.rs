// A location is a lexical storage slot followed by field or index projections.
// Unknown indices can alias each other and every constant index.
use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Place {
    pub slot: String,
    path: Vec<Option<String>>,
}

// Number of common projections consumed when following an indirect borrow.
fn projection<T: Eq>(source: &[Option<T>], access: &[Option<T>]) -> Option<usize> {
    overlaps(source, access).then(|| source.len().min(access.len()))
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
}

// An alias can be stored in a subfield of a local or a literal aggregate.
// Sources are flattened when assigned, so cyclic assignments cannot recurse.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Alias {
    path: Vec<Option<String>>,
    source: Place,
}
pub type Origins = HashMap<String, Vec<Alias>>;
pub fn merge(origins: &mut Origins, other: Origins) {
    for (slot, aliases) in other {
        let targets = origins.entry(slot).or_default();
        for a in aliases {
            if !targets.contains(&a) {
                targets.push(a)
            }
        }
    }
}
pub fn view_params(ts: &[project::Tok]) -> R<Option<Vec<usize>>> {
    let Some(end) = ts.iter().position(|t| t.0 == ")") else {
        return Ok(None);
    };
    let mut i = end + 1;
    while i < ts.len() {
        if ts[i].0 == "{" && !matches!(ts[i - 1].0.as_str(), "needs" | "fails" | "from") {
            break;
        }
        if ts[i].0 == "from" && ts.get(i + 1).is_some_and(|t| t.0 == "{") {
            let names = ts[..end]
                .windows(2)
                .filter(|w| w[1].0 == ":")
                .map(|w| &w[0].0)
                .collect::<Vec<_>>();
            let mut indices = vec![];
            for (arg, _) in ts[i + 2..].iter().take_while(|t| t.0 != "}") {
                if arg != "," {
                    indices.push(
                        names
                            .iter()
                            .position(|n| *n == arg)
                            .ok_or_else(|| format!("unknown view source {arg}"))?,
                    );
                }
            }
            return Ok(Some(indices));
        }
        i += 1;
    }
    Ok(None)
}
impl P {
    pub fn check_return(&self, start: usize, value: &str) -> R<()> {
        self.expect_type(start, value, self.frame.result.as_ref())?;
        if let Some(allowed) = &self.frame.return_sources {
            let origins = self.sources(value);
            let mut found = false;
            for a in origins {
                if self
                    .frame
                    .origins
                    .get(&a.source.slot)
                    .is_some_and(|v| !v.is_empty())
                {
                    continue;
                }
                if !allowed.contains(&a.source.slot) {
                    return Err(format!("view escapes undeclared source {}", a.source.slot));
                }
                found = true;
            }
            if !found {
                return Err("view has no declared source".into());
            }
        }
        Ok(())
    }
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
    pub fn sources(&self, value: &str) -> Vec<Alias> {
        let Some(place) = self.place(value) else {
            return self.frame.temporary.get(value).cloned().unwrap_or_default();
        };
        let mut sources = vec![Alias {
            path: vec![],
            source: place.clone(),
        }];
        if let Some(aliases) = self.frame.origins.get(&place.slot) {
            for alias in aliases {
                let Some(common) = projection(&alias.path, &place.path) else {
                    continue;
                };
                let mut next = alias.clone();
                next.source.path.extend_from_slice(&place.path[common..]);
                next.path.drain(..common);
                if !sources.contains(&next) {
                    sources.push(next)
                }
            }
        }
        sources
    }
    pub fn borrow_arg(&self, value: &str, mutable: bool, loans: &mut Vec<(Place, bool)>) -> R<()> {
        let sources = self.sources(value);
        for alias in &sources {
            for (prior, exclusive) in loans.iter() {
                if (*exclusive || mutable) && prior.overlaps(&alias.source) {
                    let reason = if *exclusive && mutable {
                        "multiple mutable arguments"
                    } else {
                        "shared and mutable arguments"
                    };
                    return Err(format!("{reason} refer to {}", alias.source.slot));
                }
            }
        }
        loans.extend(sources.into_iter().map(|a| (a.source, mutable)));
        Ok(())
    }
    pub fn alias_origin(&self, start: usize, value: &str) -> Vec<Alias> {
        if self.t[start].0 == "move" || self.is_copy(value) {
            vec![]
        } else {
            self.sources(value)
        }
    }
    pub fn track_member(&mut self, object: &str, field: String, value: &str) {
        if self.is_copy(value) {
            return;
        }
        let mut origins = self.sources(value);
        for origin in &mut origins {
            origin.path.insert(0, Some(field.clone()));
        }
        if !origins.is_empty() {
            self.frame
                .temporary
                .entry(object.into())
                .or_default()
                .extend(origins)
        }
    }
    pub fn reinitialize(&mut self, v: &str, mut origins: Vec<Alias>) {
        if let Some(place) = self.place(v) {
            if let Some(prior) = self.frame.origins.get_mut(&place.slot) {
                prior.retain(|a| !a.path.starts_with(&place.path));
            }
            if !origins.is_empty() {
                for a in &mut origins {
                    a.path.splice(0..0, place.path.clone());
                }
                self.frame
                    .origins
                    .entry(place.slot.clone())
                    .or_default()
                    .extend(origins);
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
        } else if self.frame.moved.iter().any(|p| {
            p.overlaps(&place)
                || self.frame.origins.contains_key(&place.slot)
                    && self.sources(v).iter().any(|a| p.overlaps(&a.source))
        }) {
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
    let common = projection(x, y);
    assert_eq!(common.is_none(), disjoint);
    if let Some(k) = common {
        assert!(k <= n && k <= m);
        assert!(n == k || m == k);
        assert_eq!(x[k..].len() + y[k..].len(), n.abs_diff(m));
        kani::cover!(n < m && k > 0);
        kani::cover!(n > m && k > 0);
    }
    kani::cover!(n == 0 && m == 3 && overlaps(x, y));
    kani::cover!(n == 3 && m == 3 && !overlaps(x, y));
}
