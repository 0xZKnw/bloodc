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
}
