// Facts that are unambiguous before overload and generic resolution.
// Unknown types stay unknown, including nominal aliases and option payloads.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scalar {
    Int(bool, u8),
    Number,
    Float,
    Bool,
    Str,
}

#[derive(Clone, Debug)]
pub enum Value {
    Record(String),
    Typed(Scalar),
    Integer(i128, i128),
    Vector(String),
    Callable(String),
}

fn fits(n: i128, signed: bool, bits: u8) -> bool {
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return false;
    }
    let limit = 1_i128 << (bits - u8::from(signed));
    n < limit && n >= if signed { -limit } else { 0 }
}

impl Scalar {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "{integer}" => Some(Self::Number),
            "float" => Some(Self::Float),
            "bool" => Some(Self::Bool),
            "str" => Some(Self::Str),
            "f32" | "f64" => Some(Self::Float),
            "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" => {
                Some(Self::Int(name.starts_with('i'), name[1..].parse().ok()?))
            }
            _ => None,
        }
    }
    pub fn label(self) -> String {
        match self {
            Self::Int(s, bits) => format!("{}{bits}", if s { 'i' } else { 'u' }),
            Self::Number => "{integer}".into(),
            Self::Bool => "bool".into(),
            Self::Str => "str".into(),
            Self::Float => "float".into(),
        }
    }
    pub fn check(self, actual: Option<Value>) -> R<()> {
        let got = match actual {
            None => return Ok(()),
            Some(Value::Record(name) | Value::Vector(name) | Value::Callable(name)) => name,
            Some(Value::Typed(ty)) if ty == self => return Ok(()),
            Some(Value::Typed(Self::Number)) if matches!(self, Self::Int(..) | Self::Float) => {
                return Ok(())
            }
            Some(Value::Typed(Self::Int(..))) if self == Self::Number => return Ok(()),
            Some(Value::Typed(ty)) => ty.label(),
            Some(Value::Integer(lo, hi)) => match self {
                Self::Int(s, b) => {
                    for n in [lo, hi] {
                        if !fits(n, s, b) {
                            return Err(format!("{n} out of range for {}", self.label()));
                        }
                    }
                    return Ok(());
                }
                Self::Float | Self::Number => return Ok(()),
                _ => "integer".into(),
            },
        };
        Err(format!("expected {}, found {got}", self.label()))
    }
}

pub fn integer(text: &str) -> R<(u64, Option<Scalar>)> {
    let split = text.find(['i', 'u']).unwrap_or(text.len());
    let (digits, suffix) = text.split_at(split);
    let kind = if suffix.is_empty() {
        None
    } else {
        Some(Scalar::parse(suffix).ok_or_else(|| format!("invalid integer suffix {suffix}"))?)
    };
    let n = if let Some(hex) = digits.strip_prefix("0x") {
        u64::from_str_radix(hex, 16)
    } else {
        digits.parse::<u64>()
    }
    .map_err(|_| "invalid integer literal")?;
    Ok((n, kind))
}

#[derive(Default)]
pub struct Frame {
    pub redirects: Vec<(String, String)>,
    pub captures: Vec<String>,
    pub depth: usize,
    pub lifetimes: HashMap<String, usize>,
    pub view_args: BTreeSet<String>,
    pub view_slots: BTreeSet<String>,
    pub cells: BTreeSet<String>,
    pub shared_names: BTreeSet<String>,
    pub optional_view: bool,
    pub return_sources: Option<BTreeSet<String>>,
    pub pending_errors: HashMap<String, BTreeSet<String>>,
    pub element: Option<Value>,
    pub block_value: Option<Value>,
    pub branches: HashMap<String, Value>,
    pub origins: borrow::Origins,
    pub temporary: borrow::Origins,
    pub contract: effects::Contract,
    pub propagate: String,
    pub try_depth: usize,
    pub providers: Vec<BTreeSet<String>>,
    pub moved: Vec<borrow::Place>,
    pub terminated: bool,
    pub last_exit: bool,
    pub result: Option<Value>,
    pub infallible: Option<String>,
    pub params: Vec<Option<Value>>,
    pub slots: BTreeSet<String>,
    pub names: HashMap<String, String>,
    bindings: Vec<Binding>,
}

struct Binding {
    name: String,
    previous: Option<String>,
    visible: bool,
    ty: Option<String>,
    u32: bool,
}

pub struct Initializer {
    pub record: String,
    pub field: String,
    pub line: usize,
    pub actual: Option<Value>,
}

impl P {
    pub fn condition(&mut self) -> R<String> {
        let start = self.i;
        let v = self.expr(0)?;
        self.expect_scalar(start, &v, Some(Scalar::Bool))?;
        Ok(v)
    }

    pub fn bind_local(&mut self, name: &str) {
        let slot = format!("{name}.{}", self.id());
        self.frame.lifetimes.insert(slot.clone(), self.frame.depth);
        let previous = self.frame.names.insert(name.into(), slot);
        self.frame.bindings.push(Binding {
            name: name.into(),
            previous,
            visible: self.vars.contains(name),
            ty: self.types.remove(name),
            u32: self.u32s.remove(name),
        });
    }

    pub fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let mark = self.frame.bindings.len();
        let before = self.frame.moved.clone();
        let aliases = self.frame.origins.clone();
        let outer = std::mem::take(&mut self.frame.terminated);
        self.frame.depth += 1;
        let value = f(self)?;
        self.frame.depth -= 1;
        if self.frame.terminated {
            self.frame.moved = before;
            self.frame.origins = aliases;
        }
        self.frame.last_exit = self.frame.terminated;
        self.frame.terminated = outer;
        self.end_scope(mark);
        Ok(value)
    }

    pub fn mark(&self) -> usize {
        self.frame.bindings.len()
    }

    pub fn end_scope(&mut self, mark: usize) {
        for binding in self.frame.bindings.drain(mark..).rev() {
            let Binding {
                name,
                previous,
                visible,
                ty,
                u32,
            } = binding;
            if let Some(slot) = self.frame.names.remove(&name) {
                self.frame.moved.retain(|p| p.slot != slot);
                self.frame.origins.remove(&slot);
                self.frame.lifetimes.insert(slot, usize::MAX);
            }
            if let Some(slot) = previous {
                self.frame.names.insert(name.clone(), slot);
            }
            if !visible {
                self.vars.remove(&name);
            }
            self.types.remove(&name);
            if let Some(t) = ty {
                self.types.insert(name.clone(), t);
            }
            self.u32s.remove(&name);
            if u32 {
                self.u32s.insert(name);
            }
        }
    }

    // Only classify a whole atomic expression. In particular, never infer the
    // type of a comparison from its first operand.
    pub fn scalar(&self, start: usize) -> Option<Value> {
        let mut tokens = &self.t[start..self.i];
        while tokens.len() >= 3 && tokens[0].0 == "(" && tokens.last()?.0 == ")" {
            tokens = &tokens[1..tokens.len() - 1];
        }
        let (negative, name) = match tokens {
            [(name, _)] => (false, name),
            [(minus, _), (name, _)] if minus == "-" => (true, name),
            _ => return None,
        };
        let ty = match name.as_str() {
            "true" | "false" => Scalar::Bool,
            t if t.starts_with('"') => Scalar::Str,
            t if t.as_bytes().first()?.is_ascii_digit() => {
                let t = t.replace('_', "");
                if !t.starts_with("0x")
                    && (t.contains(['.', 'e', 'E']) || t.ends_with("f32") || t.ends_with("f64"))
                {
                    Scalar::Float
                } else {
                    let (n, kind) = integer(&t).ok()?;
                    if let Some(ty) = kind {
                        ty
                    } else {
                        return Some(Value::literal(if negative {
                            -(n as i128)
                        } else {
                            n as i128
                        }));
                    }
                }
            }
            t => Scalar::parse(self.types.get(t)?)?,
        };
        Some(Value::Typed(ty))
    }

    pub fn element_type(&self, ty: &str) -> Option<Value> {
        let item = ty
            .strip_prefix("Vec<")
            .and_then(|s| s.strip_suffix('>'))
            .or_else(|| ty.strip_prefix('[')?.strip_suffix(']'))?;
        self.known_type(item)
    }

    pub fn known_type(&self, name: &str) -> Option<Value> {
        if let Some(t) = Scalar::parse(name) {
            return Some(Value::Typed(t));
        }
        if name.starts_with('|') && name.contains("|->") {
            return Some(Value::Callable(name.into()));
        }
        if name.starts_with("Vec<") {
            return self
                .element_type(name)
                .map(|t| Value::Vector(format!("Vec<{}>", t.label())));
        }
        let full = format!("{}.{name}", self.scope);
        let canonical = self
            .aliases
            .get(&full)
            .or_else(|| self.aliases.get(name))
            .map_or(name, String::as_str);
        self.records
            .contains_key(canonical)
            .then(|| Value::Record(canonical.to_owned()))
    }
    pub fn expect_type(&self, start: usize, v: &str, ty: Option<&Value>) -> R<()> {
        if let Some(expected) = ty {
            expected.check(self.fact(start, v))?;
        }
        Ok(())
    }
    pub fn fact(&self, start: usize, v: &str) -> Option<Value> {
        self.scalar(start)
            .or_else(|| self.frame.branches.get(v).cloned())
            .or_else(|| {
                let ty = self.types.get(v)?;
                self.known_type(ty)
            })
    }

    pub fn expect_scalar(&self, start: usize, v: &str, ty: Option<Scalar>) -> R<()> {
        if let Some(expected) = ty {
            expected.check(self.fact(start, v))?;
        }
        Ok(())
    }
}

#[cfg(kani)]
#[kani::proof]
fn literal_domain() {
    let n: i128 = kani::any();
    macro_rules! check {
        ($signed:ty,$unsigned:ty,$bits:expr) => {
            assert_eq!(fits(n, true, $bits), <$signed>::try_from(n).is_ok());
            assert_eq!(fits(n, false, $bits), <$unsigned>::try_from(n).is_ok());
        };
    }
    check!(i8, u8, 8);
    check!(i16, u16, 16);
    check!(i32, u32, 32);
    check!(i64, u64, 64);
    kani::cover!(n == i64::MIN as i128);
    kani::cover!(n == u64::MAX as i128 + 1);
}

#[cfg(kani)]
#[kani::proof]
fn branch_domain() {
    let a: i128 = kani::any();
    let b: i128 = kani::any();
    let c: i128 = kani::any();
    let signed: bool = kani::any();
    let bits: u8 = kani::any();
    kani::assume(matches!(bits, 8 | 16 | 32 | 64));
    let pair = Value::join(Some(Value::literal(a)), Some(Value::literal(b))).unwrap();
    let joined = Value::join(pair, Some(Value::literal(c))).unwrap();
    let Some(Value::Integer(low, high)) = joined else {
        panic!("missing range")
    };
    let fits_all = fits(a, signed, bits) && fits(b, signed, bits) && fits(c, signed, bits);
    assert_eq!(
        fits_all,
        fits(low, signed, bits) && fits(high, signed, bits)
    );
    kani::cover!(fits_all && a < b && b < c);
    kani::cover!(!fits_all && low < 0 && high > 255);
}

#[test]
fn integer_boundaries() {
    for bits in [8, 16, 32, 64] {
        for signed in [true, false] {
            let max = (1_i128 << (bits - u8::from(signed))) - 1;
            let min = if signed { -max - 1 } else { 0 };
            assert!(fits(min, signed, bits) && fits(max, signed, bits));
            assert!(!fits(min - 1, signed, bits) && !fits(max + 1, signed, bits));
        }
    }
    assert!(integer("0xffffffffffffffffu64").is_ok());
    assert!(integer("18446744073709551616").is_err());
    assert!(integer("1u8i8").is_err());
}

impl Value {
    pub fn literal(n: i128) -> Self {
        Self::Integer(n, n)
    }
    // Preserve both endpoints until a destination type fixes the integer width.
    pub fn join(a: Option<Self>, b: Option<Self>) -> R<Option<Self>> {
        match (a, b) {
            (Some(Self::Integer(a, b)), Some(Self::Integer(c, d))) => {
                Ok(Some(Self::Integer(a.min(c), b.max(d))))
            }
            (Some(x @ Self::Integer(..)), Some(y)) | (Some(y), Some(x)) => {
                y.check(Some(x))?;
                Ok(Some(y))
            }
            (x, None) | (None, x) => Ok(x),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Value::Record(name) | Value::Vector(name) | Value::Callable(name) => name.clone(),
            Value::Integer(..) => Scalar::Number.label(),
            Value::Typed(t) => t.label(),
        }
    }
    pub fn check(&self, actual: Option<Value>) -> R<()> {
        if let Value::Typed(t) = self {
            return t.check(actual);
        }
        if let Value::Callable(signature) = self {
            if actual.is_none() {
                return Err(format!("expected closure {signature}"));
            }
        }
        if let Some(value) = actual {
            if self.label() != value.label() {
                return Err(format!(
                    "expected {}, found {}",
                    self.label(),
                    value.label()
                ));
            }
        }
        Ok(())
    }
    fn kind(self) -> Option<Scalar> {
        match self {
            Value::Integer(..) => Some(Scalar::Number),
            Value::Typed(t) => Some(t),
            Value::Record(_) | Value::Vector(_) | Value::Callable(_) => None,
        }
    }
}
pub fn binary(op: &str, left: Option<Value>, right: Option<Value>) -> R<Option<Scalar>> {
    let a = left.and_then(Value::kind);
    let right_literal = right.clone();
    let b = right.and_then(Value::kind);
    if matches!(op, "+" | "-" | "*" | "/" | "%") {
        if let (Some(t @ Scalar::Int(..)), Some(Value::Integer(lo, hi))) = (a, right_literal) {
            t.check(Some(Value::Integer(lo, hi)))?;
        }
    }
    match op {
        "==" | "!=" => {
            if let (Some(a), Some(b)) = (a, b) {
                if a != b
                    && (matches!(a, Scalar::Bool | Scalar::Str)
                        || matches!(b, Scalar::Bool | Scalar::Str))
                {
                    return Err(format!("cannot compare {} with {}", a.label(), b.label()));
                }
            }
            Ok(Some(Scalar::Bool))
        }
        "is" => Ok(Some(Scalar::Bool)),
        ".." => Ok(None),
        _ => {
            for t in [a, b].into_iter().flatten() {
                if matches!(t, Scalar::Bool | Scalar::Str)
                    || (t == Scalar::Float && matches!(op, "|" | "^" | "&" | "<<" | ">>"))
                {
                    return Err(format!("operator {op} does not accept {}", t.label()));
                }
            }
            if matches!(op, "<" | "<=" | ">" | ">=") {
                return Ok(Some(Scalar::Bool));
            }
            Ok(match (a, b) {
                (Some(Scalar::Number), b) => b,
                (a, Some(Scalar::Number)) => a,
                (Some(a), Some(b)) if a == b => Some(a),
                _ => None,
            })
        }
    }
}
