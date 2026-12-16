// Native fork transfers the captured values and layer state to an isolated
// arena. Workers share OS resources via the filesystem, never arena pointers.
use super::*;
use graph::Graph;
use std::thread::{Builder, JoinHandle};

#[derive(Default)]
pub(super) struct Tasks {
    pub(super) next: V,
    pub(super) jobs: Map<V, JoinHandle<Graph>>,
}
pub(super) fn mark() -> V {
    with(|s| s.tasks.next)
}
pub(super) fn drain(mark: V) {
    let rest = with(|s| s.tasks.jobs.split_off(&mark));
    for (_, job) in rest {
        let _ = job.join();
    }
}
#[no_mangle]
pub extern "C" fn bc_spawn(f: extern "C" fn(V, V) -> V, env: V) -> V {
    let layers = with(|s| s.layers.clone());
    let mut args = vec![env];
    args.extend(layers.values());
    let graph = Graph::capture(args);
    let job = Builder::new().stack_size(8 << 20).spawn(move || {
        let mut values = graph.install().into_iter();
        let env = values.next().unwrap();
        with(|s| s.layers = layers.into_keys().zip(values).collect());
        let value = f(env, 0);
        Graph::capture(vec![value, with(|s| s.error)])
    });
    let Ok(handle) = job else {
        return raise(string("thread creation failed"));
    };
    with(|s| {
        let id = s.tasks.next;
        s.tasks.next += 1;
        s.tasks.jobs.insert(id, handle);
        id
    })
}
pub(super) fn join(id: V, optional: bool) -> io::Result<V> {
    let handle = with(|s| s.tasks.jobs.remove(&id)).ok_or(io::ErrorKind::InvalidInput)?;
    let result = handle
        .join()
        .map_err(|_| io::Error::other("task failed"))?
        .install();
    let (value, err) = (result[0], result[1]);
    if optional {
        return Ok(if err == 0 { value } else { NONE });
    }
    let out = obj();
    set(out, "@tag", string(if err == 0 { "Ok" } else { "Err" }));
    Ok(set(out, "0", if err == 0 { value } else { err }))
}

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
#[derive(Default, Debug)]
pub(super) struct Mailbox {
    queue: Mutex<(bool, VecDeque<Graph>)>,
    ready: Condvar,
}
fn result(ok: bool, value: V) -> V {
    let out = set(obj(), "@tag", string(if ok { "Ok" } else { "Err" }));
    set(set(out, "value", value), "0", value)
}
pub(super) fn communicate(op: &str, a: V, b: V) -> io::Result<V> {
    if matches!(op, "std.sync.Channel.unbounded" | "std.sync.WaitFlag.new") {
        return Ok(new(Obj::Mailbox(Arc::default())));
    }
    let Some(mail) = access(a, |o| {
        if let Obj::Mailbox(m) = o {
            Some(Arc::clone(m))
        } else {
            None
        }
    }) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut q = mail
        .queue
        .lock()
        .map_err(|_| io::Error::other("poisoned channel"))?;
    Ok(match op {
        "sink" => a,
        "release" => 0,
        "close" | "notify_all" => {
            q.0 = true;
            mail.ready.notify_all();
            0
        }
        "wait_timeout" => {
            let (q, _) = mail
                .ready
                .wait_timeout_while(q, std::time::Duration::from_nanos(bits(b)), |q| !q.0)
                .map_err(|_| io::Error::other("poisoned flag"))?;
            q.0 as V
        }
        "into_vec" => {
            q.0 = true;
            mail.ready.notify_all();
            let pending = std::mem::take(&mut q.1);
            drop(q);
            list(pending.into_iter().map(|g| g.install()[0]).collect())
        }
        "send" if q.0 => result(
            false,
            set(
                set(obj(), "@tag", string("std.sync.SendError.Closed")),
                "item",
                b,
            ),
        ),
        "send" => {
            q.1.push_back(Graph::capture(vec![b]));
            mail.ready.notify_one();
            result(true, 0)
        }
        "try_recv" => match q.1.pop_front() {
            Some(g) => result(true, g.install()[0]),
            None => result(false, string(if q.0 { "Closed" } else { "Empty" })),
        },
        "recv" => {
            while !q.0 && q.1.is_empty() {
                q = mail
                    .ready
                    .wait(q)
                    .map_err(|_| io::Error::other("poisoned channel"))?;
            }
            if let Some(g) = q.1.pop_front() {
                g.install()[0]
            } else {
                raise(set(obj(), "@tag", string("std.sync.ChannelClosed")))
            }
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    })
}

#[test]
fn transfer_and_close() {
    let ch = communicate("std.sync.Channel.unbounded", NONE, NONE).unwrap();
    let flag = communicate("std.sync.WaitFlag.new", NONE, NONE).unwrap();
    let handles = Graph::capture(vec![ch, flag]);
    let worker = std::thread::spawn(move || {
        let h = handles.install();
        let data = list(vec![string("ok")]);
        communicate("send", h[0], data).unwrap();
        push(data, 99);
        communicate("notify_all", h[1], NONE).unwrap();
    });
    assert_eq!(communicate("wait_timeout", flag, 5_000_000_000).unwrap(), 1);
    worker.join().unwrap();
    communicate("close", ch, NONE).unwrap();
    let value = communicate("recv", ch, NONE).unwrap();
    assert_eq!(len(value), 1);
    assert_eq!(text(call("index", value, 0, NONE).unwrap()), "ok");
    let err = communicate("send", ch, value).unwrap();
    assert_eq!(get(get(err, "0"), "item"), value);
    assert_eq!(communicate("recv", ch, NONE).unwrap(), NONE);
    assert_ne!(with(|s| s.error), 0);
}
