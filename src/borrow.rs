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
    pub(super) source: Place,
    pub(super) loan: bool,
    derived: bool,
    shared_capture: bool,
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
            let start = ts[..end]
                .iter()
                .position(|t| t.0 == "(")
                .ok_or("missing parameters")?;
            let names = ts[start..end]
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
// An owner in an outer or identical scope outlives the destination.
// usize::MAX marks an owner whose lexical scope already ended.
fn expired_root(
    mut origins: impl Iterator<Item = (bool, bool, usize)>,
    target: usize,
) -> Option<usize> {
    origins.position(|(loan, root, owner)| loan && root && (owner == usize::MAX || owner > target))
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(5)]
fn lexical_loans() {
    let entries: [(bool, bool, usize); 3] = kani::any();
    let n: usize = kani::any();
    let target: usize = kani::any();
    kani::assume(n <= 3);
    let result = expired_root(entries[..n].iter().copied(), target);
    let mut valid = true;
    for i in 0..3 {
        let (borrowed, root, scope) = entries[i];
        if i < n && borrowed && root {
            if valid && !(scope != usize::MAX && target >= scope) {
                assert_eq!(result, Some(i));
                valid = false;
            }
        }
    }
    assert_eq!(valid, result.is_none());
    kani::cover!(n == 3 && valid && entries[0].0 && entries[0].1 && entries[0].2 == target);
    kani::cover!(result == Some(2) && entries[2].2 == usize::MAX);
    kani::cover!(result == Some(1) && entries[1].2 != usize::MAX);
}

impl P {
    // Only roots constrain the lifetime. Intermediate aliases may be
    // shorter lived than both the original owner and the returned view.
    pub fn loan_sources(&self, v: &str) -> Vec<Alias> {
        self.sources(v)
            .into_iter()
            .filter(|a| !a.derived)
            .map(|mut a| {
                a.loan = true;
                a
            })
            .collect()
    }
    pub fn capture_sources(&mut self, env: &str, v: &str, shared: bool) -> bool {
        let captured = self
            .sources(v)
            .into_iter()
            .filter(|a| a.loan || shared || a.shared_capture)
            .map(|mut a| {
                a.shared_capture |= shared;
                a
            })
            .collect::<Vec<_>>();
        let borrowed = captured.iter().any(|a| a.loan);
        if !captured.is_empty() {
            self.frame
                .temporary
                .entry(env.into())
                .or_default()
                .extend(captured);
        }
        borrowed
    }
    pub fn check_capture_call(&self, env: &str) -> R<()> {
        if self
            .sources(env)
            .iter()
            .any(|a| a.shared_capture && !a.loan)
        {
            self.check_write(env)?;
        }
        Ok(())
    }
    pub fn check_lifetime(&self, origins: &[Alias], target: Option<&str>) -> R<()> {
        let depth = match target {
            Some(slot) => self.frame.lifetimes.get(slot).copied().unwrap_or(0),
            None => self.frame.depth,
        };
        let roots = origins.iter().map(|a| {
            let owner = self
                .frame
                .lifetimes
                .get(&a.source.slot)
                .copied()
                .unwrap_or(0);
            (a.loan, !a.derived, owner)
        });
        if let Some(i) = expired_root(roots, depth) {
            return Err(format!("view outlives source {}", origins[i].source.slot));
        }
        Ok(())
    }
    pub fn check_write(&self, v: &str) -> R<()> {
        let Some(place) = self.place(v) else {
            return Ok(());
        };
        if self.frame.view_args.contains(&place.slot) {
            return Err(format!("cannot modify view {}", place.slot));
        }
        for (slot, aliases) in &self.frame.origins {
            if !self
                .frame
                .lifetimes
                .get(slot)
                .is_some_and(|depth| *depth != usize::MAX)
            {
                continue;
            }
            for a in aliases.iter().filter(|a| a.loan) {
                if slot == &place.slot {
                    if !place.path.is_empty() && overlaps(&place.path, &a.path) {
                        return Err("cannot modify through view".into());
                    }
                    continue;
                }
                if a.source.overlaps(&place)
                    || self.sources(v).iter().any(|b| a.source.overlaps(&b.source))
                {
                    return Err(format!(
                        "cannot modify {} while borrowed by {slot}",
                        place.slot
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn store_sources(&mut self, k: &str, v: &str) -> R<()> {
        let slot = self.frame.names.get(k).map_or(k, String::as_str);
        let aliases = if self.frame.view_slots.contains(slot) {
            self.loan_sources(v)
        } else {
            self.sources(v)
        };
        if aliases.is_empty() {
            return Ok(());
        }
        if self.frame.names.contains_key(k) {
            self.check_lifetime(&aliases, Some(slot))?;
        } else {
            self.check_lifetime(&aliases, None)?;
        }
        self.frame
            .origins
            .entry(slot.into())
            .or_default()
            .extend(aliases);
        Ok(())
    }
    pub fn check_return(&self, start: usize, value: &str) -> R<()> {
        self.expect_type(start, value, self.frame.result.as_ref())?;
        if let Some(allowed) = &self.frame.return_sources {
            let origins = self.sources(value);
            let mut found = false;
            for a in origins {
                if a.derived {
                    continue;
                }
                if !allowed.contains(&a.source.slot) {
                    return Err(format!("view escapes undeclared source {}", a.source.slot));
                }
                found = true;
            }
            if !found && !(self.frame.optional_view && value == "-1") {
                return Err("view has no declared source".into());
            }
        } else if !self.is_copy(value) && self.sources(value).iter().any(|a| a.loan) {
            return Err("borrowed value escapes without a from clause".into());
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
        if let Some(aliases) = self.frame.temporary.get(value) {
            return aliases.clone();
        }
        let Some(place) = self.place(value) else {
            return vec![];
        };
        let mut sources = vec![Alias {
            path: vec![],
            source: place.clone(),
            loan: self.frame.view_args.contains(&place.slot),
            shared_capture: false,
            derived: self
                .frame
                .origins
                .get(&place.slot)
                .is_some_and(|v| v.iter().any(|a| overlaps(&a.path, &place.path))),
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
    pub fn check_mutable(&self, value: &str) -> R<()> {
        self.check_write(value)?;
        if self.sources(value).iter().any(|a| a.loan) {
            return Err("cannot mutably borrow a view".into());
        }
        Ok(())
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
        if self.t[start].0 == "move" {
            self.sources(value).into_iter().filter(|a| a.loan).collect()
        } else if self.is_copy(value) {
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
            self.check_write(v)?;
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
