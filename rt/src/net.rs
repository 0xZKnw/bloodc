use super::*;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::time::Duration;

pub(super) enum Socket {
    Listener(TcpListener),
    Stream(TcpStream),
}
fn register(socket: Socket) -> V {
    let v = obj();
    with(|s| s.sockets.insert(v, socket));
    v
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
fn stream(id: V) -> io::Result<TcpStream> {
    with(|s| match s.sockets.get(&id) {
        Some(Socket::Stream(sock)) => sock.try_clone(),
        _ => Err(invalid()),
    })
}
pub(super) fn invoke(op: &str, a: V, b: V, c: V) -> io::Result<V> {
    let addr = || SocketAddr::from((Ipv4Addr::from(a as u32), b as u16));
    Ok(match op {
        "std.sys.Dns.resolve" => list(
            (text(a).as_str(), 0)
                .to_socket_addrs()?
                .map(|addr| string(addr.ip().to_string()))
                .collect(),
        ),
        "std.sys.Net.listen" => {
            let socket = TcpListener::bind(addr())?;
            // SAFETY: socket owns a valid listening descriptor for this call.
            if unsafe { libc::listen(socket.as_raw_fd(), c as i32) } < 0 {
                return Err(io::Error::last_os_error());
            }
            register(Socket::Listener(socket))
        }
        "std.sys.Net.local_port" => with(|s| match s.sockets.get(&a) {
            Some(Socket::Listener(sock)) => sock.local_addr(),
            Some(Socket::Stream(sock)) => sock.local_addr(),
            _ => Err(invalid()),
        })?
        .port() as V,
        "std.sys.Net.accept" => {
            let (sock, _) = with(|s| match s.sockets.get(&a) {
                Some(Socket::Listener(sock)) => sock.accept(),
                _ => Err(invalid()),
            })?;
            register(Socket::Stream(sock))
        }
        "std.sys.Net.connect" => {
            let sock = if c == NONE {
                TcpStream::connect(addr())?
            } else {
                let sec = integer(get(c, "sec")).ok_or_else(invalid)?;
                let ns = integer(get(c, "nsec")).ok_or_else(invalid)?;
                if !(0..1_000_000_000).contains(&ns) {
                    return Err(invalid());
                }
                let timeout = Duration::new(sec.try_into().map_err(|_| invalid())?, ns as u32);
                let sock = TcpStream::connect_timeout(&addr(), timeout)?;
                sock.set_read_timeout(Some(timeout))?;
                sock.set_write_timeout(Some(timeout))?;
                sock
            };
            register(Socket::Stream(sock))
        }
        "std.sys.Net.send" => {
            stream(a)?.write_all(&bytes(b))?;
            0
        }
        "std.sys.Net.recv" | "std.sys.Net.recv_upto" => {
            let mut buf = vec![0; c.min(32768) as usize];
            let n = stream(a)?.read(&mut buf)?;
            codec::append(b, &buf[..n])?;
            n as V
        }
        "std.sys.Net.close" => {
            with(|s| s.sockets.remove(&a)).ok_or_else(invalid)?;
            0
        }
        _ => return Err(invalid()),
    })
}

#[test]
fn loopback() {
    let ip = 0x7f000001;
    let l = invoke("std.sys.Net.listen", ip, 0, 8).unwrap();
    let port = invoke("std.sys.Net.local_port", l, NONE, NONE).unwrap();
    let time = set(set(obj(), "sec", 2), "nsec", 0);
    let client = invoke("std.sys.Net.connect", ip, port, time).unwrap();
    let server = invoke("std.sys.Net.accept", l, NONE, NONE).unwrap();
    invoke("std.sys.Net.send", client, string("abc"), NONE).unwrap();
    let buf = new(Obj::B(vec![0]));
    assert_eq!(invoke("std.sys.Net.recv_upto", server, buf, 1).unwrap(), 1);
    assert_eq!(bytes(buf), [0, b'a']);
    for id in [l, client, server] {
        invoke("std.sys.Net.close", id, NONE, NONE).unwrap();
        assert!(invoke("std.sys.Net.close", id, NONE, NONE).is_err());
    }
}
