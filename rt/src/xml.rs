// Keep byte offsets into the original UTF-8 input. The consumer handles
// nesting and decodes entities only for the fields that it reads.
use super::*;
use quick_xml::{events::Event, Reader};

fn tokens(input: &str, max_attrs: V) -> Option<V> {
    let mut reader = Reader::from_str(input);
    reader.config_mut().enable_all_checks(true);
    let mut out = vec![];
    let mut start = 0;
    loop {
        let event = reader.read_event().ok()?;
        let end = reader.buffer_position();
        let mut count = 0;
        let (kind, offset, n) = match &event {
            Event::Text(_) | Event::GeneralRef(_) => continue,
            Event::Start(tag) | Event::Empty(tag) => {
                for attr in tag.attributes() {
                    attr.ok()?;
                    count += 1;
                    if count > max_attrs {
                        return None;
                    }
                }
                (
                    if matches!(event, Event::Empty(_)) {
                        "EmptyTag"
                    } else {
                        "StartTag"
                    },
                    1,
                    tag.name().as_ref().len(),
                )
            }
            Event::End(tag) => ("EndTag", 2, tag.name().as_ref().len()),
            Event::Decl(_) => ("Pi", 2, 3),
            Event::PI(pi) => ("Pi", 2, pi.target().len()),
            Event::Eof => ("Eof", 0, 0),
            _ => return None,
        };
        let open = if kind == "Eof" {
            end
        } else {
            // Use the reader position before the markup, including any
            // preceding entity references as part of the same text span.
            input.get(start as usize..end as usize)?.find('<')? as V + start
        };
        if open > start {
            out.push(token("Text", start, open, 0, 0, 0));
        }
        if kind == "Eof" {
            break;
        }
        out.push(token(
            kind,
            open,
            end,
            open + offset,
            open + offset + n as V,
            count,
        ));
        start = end;
    }
    out.reverse();
    Some(list(out))
}

fn token(kind: &str, start: V, end: V, name_start: V, name_end: V, attrs: V) -> V {
    let t = set(obj(), "kind", string(kind));
    for (field, val) in [
        ("start", start),
        ("end", end),
        ("name_start", name_start),
        ("name_end", name_end),
        ("attr_count", attrs),
    ] {
        set(t, field, val);
    }
    set(set(obj(), "@tag", string("Token")), "0", t)
}

pub fn invoke(op: &str, a: V, b: V) -> V {
    match op {
        "xml.decode" => {
            let input = text(a);
            quick_xml::escape::unescape(&input).map_or(a, |s| string(s.into_owned()))
        }
        "xml.Scanner.with_options" => {
            let scanner = set(obj(), "max", get(a, "max_attributes"));
            set(scanner, "input", string(""))
        }
        "xml.push" => {
            push(get(a, "input"), b);
            0
        }
        "xml.finish" => {
            let items = tokens(&text(get(a, "input")), get(a, "max"));
            set(a, "tokens", items.unwrap_or(NONE));
            0
        }
        "xml.next" => {
            let items = get(a, "tokens");
            if items == NONE {
                return NONE;
            }
            access(items, |o| if let Obj::L(v) = o { v.pop() } else { None })
                .unwrap_or_else(|| string("Eof"))
        }
        _ => unreachable!(),
    }
}

#[test]
fn offsets_entities_and_invalid_input() {
    let source = "<a id='1'>é&amp;x</a>";
    let scanner = invoke(
        "xml.Scanner.with_options",
        set(obj(), "max_attributes", 1),
        0,
    );
    invoke("xml.push", scanner, string(source));
    invoke("xml.finish", scanner, 0);
    for (kind, span) in [
        ("StartTag", "<a id='1'>"),
        ("Text", "é&amp;x"),
        ("EndTag", "</a>"),
    ] {
        let t = get(invoke("xml.next", scanner, 0), "0");
        assert_eq!(text(get(t, "kind")), kind);
        assert_eq!(
            &source[get(t, "start") as usize..get(t, "end") as usize],
            span
        );
    }
    assert_eq!(text(invoke("xml.next", scanner, 0)), "Eof");
    assert_eq!(text(invoke("xml.decode", string("é&amp;x"), 0)), "é&x");
    assert!(tokens(source, 0).is_none());
    assert!(tokens("<a></b>", 1).is_none());
}
