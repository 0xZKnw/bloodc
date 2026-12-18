use super::*;

fn usage(kind: &str, flag: &str) -> V {
    let detail = set(obj(), "@tag", string(kind));
    set(detail, "flag", string(flag));
    let error = set(obj(), "@tag", string("Error"));
    set(error, "0", detail);
    let usage = set(obj(), "kind", error);
    raise(set(usage, "message", string(format!("{kind}: {flag}"))))
}

pub fn parse(args: V, schema: V) -> io::Result<V> {
    let fields: Map<String, serde_json::Value> = serde_json::from_str(&text(schema))?;
    let result = obj();
    let mut flags = Map::new();
    for (name, field) in &fields {
        let value = match field["type"].as_str() {
            Some("Vec<str>") => list(vec![]),
            Some("bool") => 0,
            _ => NONE,
        };
        set(result, name, value);
        for key in ["flag", "short"] {
            if let Some(flag) = field[key].as_str() {
                flags.insert(flag, (name, field));
            }
        }
    }
    let raw = access(args, |o| {
        if let Obj::L(v) = o {
            Some(v.clone())
        } else {
            None
        }
    })
    .ok_or(io::ErrorKind::InvalidInput)?;
    let mut iter = raw.into_iter();
    let mut positional = false;
    while let Some(arg) = iter.next() {
        let word = text(arg);
        if !positional && word == "--" {
            positional = true;
            continue;
        }
        let (flag, inline) = if !positional && word.starts_with('-') && word != "-" {
            word.split_once('=')
                .map_or((word.as_str(), None), |(k, v)| (k, Some(v)))
        } else {
            ("", None)
        };
        let Some(&(name, field)) = flags.get(flag) else {
            return Ok(usage("UnknownFlag", &word));
        };
        if field["type"] == "bool" {
            if inline.is_some() {
                return Ok(usage("UnexpectedValue", flag));
            }
            set(result, name, 1);
            continue;
        }
        let value = if flag.is_empty() {
            arg
        } else if let Some(value) = inline {
            string(value)
        } else if let Some(value) = iter.next() {
            value
        } else {
            return Ok(usage("MissingValue", flag));
        };
        if field["type"] == "Vec<str>" {
            push(get(result, name), value);
        } else if get(result, name) != NONE && field["last_wins"] != true {
            return Ok(usage("DuplicateFlag", flag));
        } else {
            set(result, name, value);
        }
    }
    Ok(result)
}
