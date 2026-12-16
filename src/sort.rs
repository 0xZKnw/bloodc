use super::*;
impl P {
    // Stable insertion sort. Emit the comparator in the inner loop so that
    // it can capture the surrounding locals without an indirect callback.
    pub fn sort_by(&mut self, array: &str, key: bool) -> R<()> {
        self.need("|")?;
        let a = self.take()?;
        self.need(":")?;
        self.ty()?;
        let b = if key {
            self.id()
        } else {
            self.need(",")?;
            let b = self.take()?;
            self.need(":")?;
            self.ty()?;
            b
        };
        self.need("|")?;
        self.need("->")?;
        if self.eat("std") {
            self.need(".")?;
        }
        let result = self.take()?;
        if (key && !matches!(result.as_str(), "str" | "u64" | "u32" | "u8"))
            || (!key && result != "Ordering")
        {
            return Err("unsupported sort key".into());
        }
        let i = self.id();
        let j = self.id();
        let outer = self.id();
        let start = self.id();
        let inner = self.id();
        let compare = self.id();
        let swap = self.id();
        let advance = self.id();
        let done = self.id();
        let len = self.rt("len", &[array]);
        self.save(&i, "1");
        self.jump(&outer);
        self.label(&outer);
        let at = self.load(&i);
        let more = self.cmp("ult", &at, &len);
        self.branch(&more, &start, &done);
        self.label(&start);
        self.save(&j, &at);
        self.jump(&inner);
        self.label(&inner);
        let ix = self.load(&j);
        self.branch(&ix, &compare, &advance);
        self.label(&compare);
        let prev = self.val(&format!("sub i64 {ix}, 1"));
        let left = self.rt("index", &[array, &prev]);
        let right = self.rt("index", &[array, &ix]);
        let mut saved = vec![];
        for k in [&a, &b] {
            if self.vars.contains(k) {
                saved.push((k, self.load(k)))
            }
        }
        self.save(&a, &left);
        self.save(&b, &right);
        let start = self.i;
        let ord = self.value_block()?;
        let gt = if key {
            self.i = start;
            self.save(&a, &right);
            let second = self.value_block()?;
            if result == "str" {
                let cmp = self.rt("std.text.cmp", &[&ord, &second]);
                let greater = self.lit("Ordering.Greater");
                self.rt("eq", &[&cmp, &greater])
            } else {
                self.cmp("ugt", &ord, &second)
            }
        } else {
            let greater = self.lit("Ordering.Greater");
            self.rt("eq", &[&ord, &greater])
        };
        self.need(")")?;
        for (name, value) in saved {
            self.save(name, &value)
        }
        self.branch(&gt, &swap, &advance);
        self.label(&swap);
        self.rt("assign", &[array, &prev, &right]);
        self.rt("assign", &[array, &ix, &left]);
        self.save(&j, &prev);
        self.jump(&inner);
        self.label(&advance);
        let next = self.val(&format!("add i64 {at}, 1"));
        self.save(&i, &next);
        self.jump(&outer);
        self.label(&done);
        Ok(())
    }
}
