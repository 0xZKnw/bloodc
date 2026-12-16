use super::*;

// Small unsigned integers are immediate. Box the rest so that negative
// numbers and high-bit u64s can never be confused with handles or None.
fn immediate(n: i128) -> Option<V> {
    (0..H as i128).contains(&n).then_some(n as V)
}

fn normalize(n: i128) -> i128 {
    if n < i64::MIN as i128 || n > u64::MAX as i128 {
        n as u64 as i128
    } else {
        n
    }
}

pub fn int(n: i128) -> V {
    let n = normalize(n);
    immediate(n).unwrap_or_else(|| new(Obj::Int(n)))
}

pub fn integer(v: V) -> Option<i128> {
    if v < H {
        Some(v as i128)
    } else if v == NONE {
        None
    } else {
        access(v, |o| match o {
            Obj::Int(n) => Some(*n),
            _ => None,
        })
    }
}

pub fn bits(v: V) -> u64 {
    integer(v).expect("integer required") as u64
}

// Keep sign extension through the operation. Converting both inputs to u64
// first would turn a negative result into a large positive float on conversion.
fn combine(op: &str, a: i128, b: i128) -> i128 {
    match op {
        "&" => a & b,
        "|" => a | b,
        "^" => a ^ b,
        _ => unreachable!(),
    }
}

pub fn bitwise(op: &str, a: V, b: V) -> io::Result<V> {
    let a = integer(a).ok_or(io::ErrorKind::InvalidInput)?;
    let b = integer(b).ok_or(io::ErrorKind::InvalidInput)?;
    Ok(int(combine(op, a, b)))
}

#[cfg(kani)]
#[kani::proof]
fn bitwise_signedness() {
    let a: i64 = kani::any();
    let b: i64 = kani::any();
    macro_rules! check {
        ($op:tt) => {
            assert_eq!(combine(stringify!($op), a as i128, b as i128), (a $op b) as i128);
            assert_eq!(combine(stringify!($op), a as u64 as i128, b as u64 as i128),
                ((a as u64) $op (b as u64)) as i128);
        };
    }
    check!(&);
    check!(|);
    check!(^);
    kani::cover!(a < 0 && b > 0);
}

pub fn arithmetic(op: &str, a: V, b: V) -> io::Result<V> {
    if let (Some(x), Some(y)) = (integer(a), integer(b)) {
        return Ok(match op {
            "<" => (x < y) as V,
            ">" => (x > y) as V,
            "<=" => (x <= y) as V,
            ">=" => (x >= y) as V,
            "/" | "%" if y == 0 => return Err(io::ErrorKind::InvalidInput.into()),
            "+" => int(x + y),
            "-" => int(x - y),
            "*" => int(x.wrapping_mul(y)),
            "/" => int(x / y),
            "%" => int(x % y),
            _ => unreachable!(),
        });
    }
    let (x, y) = (number(a), number(b));
    Ok(match op {
        "<" => (x < y) as V,
        ">" => (x > y) as V,
        "<=" => (x <= y) as V,
        ">=" => (x >= y) as V,
        _ => new(Obj::F(match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x * y,
            "/" => x / y,
            "%" => x % y,
            _ => unreachable!(),
        })),
    })
}

#[cfg(kani)]
#[kani::proof]
fn immediate_domain() {
    let n: i128 = kani::any();
    if let Some(v) = immediate(n) {
        assert!(v < H && v != NONE && v as i128 == n);
    } else {
        assert!(n < 0 || n >= H as i128);
    }
    kani::cover!(n == -1);
    kani::cover!(n == H as i128 - 1);
    kani::cover!(n == u64::MAX as i128);
}

#[test]
fn signed_and_unsigned_are_distinct_from_handles() {
    for n in [
        -1,
        i64::MIN as i128,
        0,
        H as i128 - 1,
        H as i128,
        u64::MAX as i128,
    ] {
        let v = int(n);
        assert_ne!(v, NONE);
        assert_eq!(integer(v), Some(n));
        assert_eq!(bits(v), n as u64);
    }
    assert_eq!(integer(NONE), None);
    assert_eq!(integer(arithmetic("-", 0, 1).unwrap()), Some(-1));
    assert!(arithmetic("/", 1, 0).is_err());
}

#[cfg(kani)]
#[kani::proof]
fn normalization_preserves_low_bits() {
    let n: i128 = kani::any();
    let result = normalize(n);
    assert_eq!(result as u64, n as u64);
    assert!(result >= i64::MIN as i128 && result <= u64::MAX as i128);
    if (i64::MIN as i128..=u64::MAX as i128).contains(&n) {
        assert_eq!(result, n);
    }
    kani::cover!(n < i64::MIN as i128);
    kani::cover!(n > u64::MAX as i128);
}
