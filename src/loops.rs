use super::*;
use borrow::{Origins, Place};

// Flow reaching a break is independent of the path returning to the header.
// Only slots visible at the header can carry a move between iterations.
pub struct Loop {
    pub top: String,
    pub done: String,
    pub recur: Option<String>,
    slots: BTreeSet<String>,
    entry: Vec<Place>,
    aliases: Origins,
    exits: Vec<Place>,
    result: Option<Value>,
    valued: Option<bool>,
}
fn redirect<'a, T: PartialEq<Q>, Q: ?Sized>(edges: &'a [(T, T)], label: &Q) -> Option<&'a T> {
    edges
        .iter()
        .rev()
        .find(|(from, _)| from == label)
        .map(|(_, to)| to)
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(5)]
fn nested_cleanup() {
    let edges: [(u8, u8); 3] = kani::any();
    let label: u8 = kani::any();
    let n: usize = kani::any();
    kani::assume(n <= 3);
    let mut expected = None;
    for &(from, to) in &edges[..n] {
        if from == label {
            expected = Some(to)
        }
    }
    assert_eq!(redirect(&edges[..n], &label).copied(), expected);
    kani::cover!(n == 0 && expected.is_none());
    kani::cover!(n == 3 && edges[0].0 == label && edges[2].0 == label && edges[0].1 != edges[2].1);
}

impl P {
    pub fn target<'a>(&'a self, label: &'a str) -> &'a str {
        redirect(&self.frame.redirects, label).map_or(label, String::as_str)
    }
    // Emit each deferred body once. All exits from the iteration pass through
    // this dispatcher, including exits to the enclosing function or catch.
    pub fn loop_body(&mut self) -> R<()> {
        let start = self.i;
        self.skip("{", "}")?;
        let cleanup = self.t[start..self.i]
            .iter()
            .any(|t| matches!(t.0.as_str(), "defer" | "errdefer"));
        self.i = start;
        if !cleanup {
            return self.block(false);
        }
        let state = self.loops.last().unwrap();
        let top = state.top.clone();
        let mut exits = vec![
            top.clone(),
            state.done.clone(),
            self.exit.clone(),
            self.catch.clone(),
        ];
        let recur = self.recur_args.get(&top).cloned();
        if recur.is_some() {
            let id = self.id();
            self.loops.last_mut().unwrap().recur = Some(id.clone());
            exits.push(id);
        }
        let base = self.deferred.len();
        let mark = self.frame.redirects.len();
        for exit in &exits {
            let edge = self.id();
            self.frame.redirects.push((exit.clone(), edge));
        }
        self.block(false)?;
        self.jump(&top);
        let edges = self.frame.redirects.split_off(mark);
        let drain = self.id();
        let action = self.id();
        for (i, (_, edge)) in edges.iter().enumerate() {
            self.label(edge);
            self.save(&action, &i.to_string());
            self.jump(&drain);
        }
        self.label(&drain);
        self.run_deferred(base);
        let id = self.load(&action);
        let next = self.id();
        let mut switch = format!("switch i64 {id}, label %{next} [");
        for (i, exit) in exits.iter().enumerate().skip(1) {
            switch += &format!(" i64 {i}, label %{}", self.target(exit));
        }
        self.emit(&format!("{switch} ]"));
        if let Some(keys) = recur {
            self.label(exits.last().unwrap());
            for key in keys {
                let value = self.load(&format!(".next.{top}.{key}"));
                self.save(&key, &value);
            }
            self.jump(&top);
        }
        self.label(&next);
        Ok(())
    }

    pub fn begin_iter(&mut self, top: String, done: String, fresh: Option<&str>, may_skip: bool) {
        let slots = self
            .vars
            .iter()
            .filter(|v| Some(v.as_str()) != fresh)
            .map(|v| self.frame.names.get(v).unwrap_or(v).clone())
            .collect();
        self.loops.push(Loop {
            top,
            done,
            slots,
            recur: None,
            entry: self.frame.moved.clone(),
            aliases: self.frame.origins.clone(),
            exits: if may_skip {
                self.frame.moved.clone()
            } else {
                vec![]
            },
            result: None,
            valued: None,
        });
    }
    pub fn check_back_edge(&self) -> R<()> {
        let state = self.loops.last().ok_or("continue outside loop")?;
        for p in &self.frame.moved {
            if state.slots.contains(&p.slot) && !state.entry.contains(p) {
                return Err(format!("use after move of {} on next iteration", p.slot));
            }
        }
        Ok(())
    }
    pub fn record_break(&mut self, valued: bool, result: Option<Value>) -> R<()> {
        let state = self.loops.last_mut().ok_or("break outside loop")?;
        if state.valued.is_some_and(|v| v != valued) {
            return Err("inconsistent loop break values".into());
        }
        state.valued = Some(valued);
        state.result = Value::join(state.result.take(), result)?;
        state.exits.extend(
            self.frame
                .moved
                .iter()
                .filter(|p| state.slots.contains(&p.slot))
                .cloned(),
        );
        borrow::merge(&mut state.aliases, self.frame.origins.clone());
        Ok(())
    }
    pub fn end_iter(&mut self) -> R<Option<Value>> {
        self.check_back_edge()?;
        let state = self.loops.pop().unwrap();
        self.jump(&state.top);
        self.label(&state.done);
        self.join_moves(state.exits);
        borrow::merge(&mut self.frame.origins, state.aliases);
        Ok(state.result)
    }

    // while i < end { if path[i].field == key { ... } i = i + 1u32 }
    // When key is absent the sole effect is advancing i to end. Only
    // consider pure, invariant paths and local unsigned loop counters.
    pub fn skip_absent(&mut self, start: usize, exit: &str) {
        if self.i != start + 3
            || self.t[start + 1].0 != "<"
            || self.at(0) != "{"
            || self.at(1) != "if"
        {
            return;
        }
        let index = self.t[start].0.clone();
        let limit = self.t[start + 2].0.clone();
        let unsigned = |name: &str| {
            self.types.get(name).is_some_and(|t| t == "u32") && self.vars.contains(name)
        };
        if !unsigned(&index) || !unsigned(&limit) || index == limit {
            return;
        }
        // The counter must be a local value, never a reference that could
        // also be read through the search key or a path component.
        if !self
            .frame
            .names
            .get(&index)
            .is_some_and(|slot| !self.frame.cells.contains(slot))
        {
            return;
        }
        let base = self.at(2).to_owned();
        if base == index || !self.vars.contains(&base) {
            return;
        }
        let mut j = 3;
        let mut path = vec![];
        loop {
            let name = self.at(j + 1);
            match self.at(j) {
                "." if name != "len" && name.starts_with(|c: char| c.is_ascii_lowercase()) => {
                    path.push((false, name.to_owned()));
                    j += 2;
                }
                "[" if self.at(j + 2) == "]" && name == index => break,
                "[" if self.at(j + 2) == "]" && self.vars.contains(name) => {
                    path.push((true, name.to_owned()));
                    j += 3;
                }
                _ => return,
            }
        }
        let field = self.at(j + 4).to_owned();
        let key = self.at(j + 6).to_owned();
        if self.at(j + 3) != "."
            || field == "len"
            || !field.starts_with(|c: char| c.is_ascii_lowercase())
            || self.at(j + 5) != "=="
            || key == index
            || !self.vars.contains(&key)
            || self.at(j + 7) != "{"
        {
            return;
        }
        j += 8;
        let mut depth = 1;
        while depth > 0 {
            match self.at(j) {
                "" => return,
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
            j += 1;
        }
        let tail = [index.as_str(), "=", &index, "+", "1u32", "}"];
        if !tail.iter().enumerate().all(|(k, &t)| self.at(j + k) == t) {
            return;
        }
        let mut list = self.load(&base);
        for (subscript, name) in path {
            list = if subscript {
                let sub = self.load(&name);
                self.rt("index", &[&list, &sub])
            } else {
                self.field(&list, &name)
            };
        }
        let needle = self.load(&key);
        let bound = self.load(&limit);
        let absent = self.rt(&format!("absent.{field}"), &[&list, &needle, &bound]);
        let skip = self.id();
        let normal = self.id();
        self.branch(&absent, &skip, &normal);
        self.label(&skip);
        self.save(&index, &bound);
        self.jump(exit);
        self.label(&normal);
    }
}
