// Keep the escaped request path intact for signed URLs. Single-hop callers
// handle redirects themselves. The default HTTPS client follows public URLs.
use super::*;
use std::time::Duration;
use ureq::http::{HeaderName, HeaderValue, Method, Request, Uri};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
fn parsed(s: &str) -> io::Result<Uri> {
    let uri: Uri = s.parse().map_err(|_| invalid())?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.host().is_none()
        || uri.authority().is_none_or(|a| {
            a.as_str().contains('@') || (a.port().is_some() && uri.port_u16().is_none())
        })
        || s.contains('#')
        || s.contains('\\')
        || url::Url::parse(s).is_err()
    {
        return Err(invalid());
    }
    Ok(uri)
}
fn record(s: &str) -> io::Result<V> {
    let uri = parsed(s)?;
    let v = obj();
    set(v, "url", string(s));
    set(v, "host", string(uri.host().ok_or_else(invalid)?));
    set(
        v,
        "port",
        uri.port_u16()
            .unwrap_or(if uri.scheme_str() == Some("http") {
                80
            } else {
                443
            }) as V,
    );
    Ok(v)
}
fn headers(s: &str) -> io::Result<Vec<(&str, &str)>> {
    s.trim_end_matches("\r\n")
        .split("\r\n")
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (key, value) = line.split_once(':').ok_or_else(invalid)?;
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| invalid())?;
            if matches!(
                name.as_str(),
                "host" | "transfer-encoding" | "content-length" | "connection"
            ) {
                return Err(invalid());
            }
            HeaderValue::from_str(value).map_err(|_| invalid())?;
            Ok((key, value.trim()))
        })
        .collect()
}
fn head(args: V) -> io::Result<V> {
    let [method, url, accept, extra, size, keep] =
        process::array(args)?.try_into().map_err(|_| invalid())?;
    let uri = parsed(&text(get(url, "url")))?;
    let verb =
        Method::from_bytes(text(method).to_ascii_uppercase().as_bytes()).map_err(|_| invalid())?;
    let host = uri.authority().ok_or_else(invalid)?;
    let path = uri.path_and_query().map_or("/", |pq| pq.as_str());
    let accept = text(accept);
    HeaderValue::from_str(&accept).map_err(|_| invalid())?;
    let mut out = format!("{verb} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: {accept}\r\n");
    for (name, value) in headers(&text(extra))? {
        out += &format!("{name}: {value}\r\n");
    }
    if size != NONE {
        out += &format!("Content-Length: {size}\r\n");
    }
    if keep == 0 {
        out += "Connection: close\r\n";
    }
    Ok(string(out + "\r\n"))
}
fn error(tag: &str) -> V {
    set(obj(), "@tag", string(format!("http.FetchError.{tag}")))
}
fn network_error(e: &io::Error) -> V {
    // Keep connection failures portable for clients that match Linux errno values.
    let code = match e.kind() {
        io::ErrorKind::ConnectionRefused => 111,
        io::ErrorKind::ConnectionReset => 104,
        io::ErrorKind::NetworkUnreachable => 101,
        io::ErrorKind::HostUnreachable => 113,
        _ => e.raw_os_error().unwrap_or_default(),
    };
    let kind = set(obj(), "code", int(code as i128));
    let err = set(set(obj(), "kind", kind), "message", string(e.to_string()));
    raise(set(error("Network"), "err", err))
}
use ureq::tls::{parse_pem, PemItem, RootCerts, TlsConfig};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{DefaultConnector, NextTimeout},
};

fn certificates(data: &[u8]) -> io::Result<RootCerts> {
    let mut certs = vec![];
    for item in parse_pem(data) {
        if let PemItem::Certificate(cert) = item.map_err(|_| invalid())? {
            certs.push(cert);
        }
    }
    if certs.is_empty() {
        return Err(invalid());
    }
    Ok(certs.into())
}
pub(super) fn trust_store(data: V) -> io::Result<V> {
    let [pem] = process::array(data)?.try_into().map_err(|_| invalid())?;
    let pem = bytes(pem);
    certificates(&pem)?;
    Ok(set(obj(), "pem", new(Obj::B(pem))))
}

#[derive(Debug)]
struct PublicResolver;
fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || matches!(
                    v.octets(),
                    [0 | 224..=255, ..] | [100, 64..=127, ..] | [198, 18 | 19, ..] | [192, 0, 0, _]
                ))
        }
        IpAddr::V6(v) => {
            matches!(v.segments()[0], 0x2000..=0x3fff)
                && !matches!(v.segments(), [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..])
        }
    }
}
impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addrs = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for addr in addrs.iter().filter(|a| public_ip(a.ip())) {
            public.push(*addr);
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}
fn fetch(req: V, roots: V) -> io::Result<V> {
    let raw = get(req, "url");
    let Ok(uri) = parsed(&text(raw)) else {
        return Ok(raise(set(error("BadUrl"), "url", raw)));
    };
    let public = get(req, "allow_private_ips") != 1;
    let redirects = match get(req, "max_redirects") {
        NONE if public => 5,
        n @ 0..=10 => n,
        _ => return Err(invalid()),
    };
    if !public && redirects != 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if (uri.scheme_str() == Some("http") && get(req, "allow_http") != 1)
        || (uri.scheme_str() == Some("https") && roots != 1 && get(roots, "pem") == NONE)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut method = text(get(req, "method")).to_ascii_uppercase();
    if method.is_empty() {
        method = "GET".into();
    }
    let mut request = Request::builder().method(method.as_str()).uri(uri);
    for (name, val) in headers(&text(get(req, "headers")))? {
        request = request.header(name, val);
    }
    let value = get(get(req, "body"), "value");
    let body = if value == NONE { vec![] } else { bytes(value) };
    let request = request.body(body.as_slice()).map_err(|_| invalid())?;
    let timeout = get(req, "timeout_ms");
    if timeout == NONE || timeout == 0 {
        return Err(invalid());
    }
    let mut config = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(get(req, "allow_http") != 1);
    let pem = get(roots, "pem");
    if pem != NONE {
        let tls = TlsConfig::builder()
            .root_certs(certificates(&bytes(pem))?)
            .build();
        config = config.tls_config(tls);
    }
    let config = config
        .timeout_global(Some(Duration::from_millis(timeout)))
        .http_status_as_error(false)
        .max_redirects(redirects as _)
        .build();
    let agent = if public {
        ureq::Agent::with_parts(config, DefaultConnector::default(), PublicResolver)
    } else {
        config.into()
    };
    let mut response = match agent.run(request) {
        Ok(r) => r,
        Err(ureq::Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
            return Ok(raise(error("Short")));
        }
        Err(ureq::Error::Io(e)) => return Ok(network_error(&e)),
        Err(ureq::Error::Timeout(_)) => return Ok(raise(error("Timeout"))),
        Err(ureq::Error::HostNotFound) => return Ok(raise(error("NoAddress"))),
        Err(e @ (ureq::Error::Tls(_) | ureq::Error::Rustls(_))) => {
            return Ok(raise(set(error("Tls"), "err", string(e.to_string()))))
        }
        Err(e) => {
            return Ok(raise(set(
                error("Network"),
                "err",
                set(obj(), "kind", string(e.to_string())),
            )))
        }
    };
    let mut h = String::new();
    for (name, value) in response.headers() {
        h += &format!("{name}: {}\r\n", value.to_str().map_err(|_| invalid())?);
    }
    let limit = get(req, "max_bytes");
    let mut data = vec![];
    let read = response
        .body_mut()
        .as_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut data);
    if data.len() as V > limit {
        return Ok(raise(set(error("TooLarge"), "limit", limit)));
    }
    if let Err(e) = read {
        return Ok(match e.kind() {
            io::ErrorKind::TimedOut => raise(error("Timeout")),
            io::ErrorKind::UnexpectedEof => raise(error("Short")),
            _ => network_error(&e),
        });
    }
    let reply = obj();
    set(reply, "headers", string(h));
    set(reply, "status", response.status().as_u16() as V);
    set(reply, "final_url", raw);
    Ok(set(reply, "body", new(Obj::B(data))))
}
pub fn invoke(op: &str, a: V, b: V) -> io::Result<V> {
    match op {
        "http.parse_url" => record(&text(a)).or_else(|_| Ok(raise(set(error("BadUrl"), "url", a)))),
        "http.format_request_head" => head(a),
        "http.fetch" => fetch(a, b),
        "http.url_text" => Ok(get(a, "url")),
        "http.resolve_location" => {
            let base = url::Url::parse(&text(get(a, "url"))).map_err(|_| invalid())?;
            record(base.join(&text(b)).map_err(|_| invalid())?.as_str())
        }
        "http.is_redirect" => Ok(matches!(a, 301 | 302 | 303 | 307 | 308) as V),
        _ => Err(invalid()),
    }
}
#[test]
fn rejects_header_injection_and_invalid_origins() {
    for s in [
        "Host: elsewhere",
        "cOntent-length: 555",
        "X: a\nb",
        "transfer-encoding: chunked",
    ] {
        assert!(headers(s).is_err());
    }
    for s in [
        "ftp://x",
        "https://a@b/",
        "http://localhost:65536",
        "https://x/#f",
    ] {
        assert!(parsed(s).is_err());
    }
    assert_eq!(parsed("https://x/a%2Fb?z=4").unwrap().path(), "/a%2Fb");
}

#[test]
fn loopback_redirect_and_body_limit() {
    use std::net::TcpListener;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/a%2Fb", server.local_addr().unwrap());
    let serving = std::thread::spawn(move || {
        for body in [b"abc".as_slice(), b"abc", b"x", b""] {
            let (mut sock, _) = server.accept().unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                sock.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(request.starts_with(b"GET /a%2Fb HTTP/1.1\r\n"));
            sock.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 3\r\nConnection: close\r\n\r\n").unwrap();
            sock.write_all(body).unwrap();
        }
    });
    let req = set(obj(), "url", string(url));
    for (key, n) in [
        ("allow_private_ips", 1),
        ("allow_http", 1),
        ("max_redirects", 0),
        ("timeout_ms", 3000),
        ("max_bytes", 3),
    ] {
        set(req, key, n);
    }
    let reply = fetch(req, NONE).unwrap();
    assert_eq!(get(reply, "status"), 302);
    assert_eq!(bytes(get(reply, "body")), b"abc");
    set(req, "max_bytes", 2);
    assert_eq!(fetch(req, NONE).unwrap(), NONE);
    assert_eq!(
        text(get(with(|s| s.error), "@tag")),
        "http.FetchError.TooLarge"
    );
    set(req, "max_bytes", 3);
    for _ in 0..2 {
        assert_eq!(fetch(req, NONE).unwrap(), NONE);
        assert_eq!(
            text(get(call("catch", 0, 0, 0).unwrap(), "@tag")),
            "http.FetchError.Short"
        );
    }
    serving.join().unwrap();
}

#[test]
fn connect_errors_preserve_the_network_kind_and_code() {
    for (kind, code) in [
        (io::ErrorKind::ConnectionRefused, 111),
        (io::ErrorKind::ConnectionReset, 104),
        (io::ErrorKind::NetworkUnreachable, 101),
        (io::ErrorKind::HostUnreachable, 113),
    ] {
        assert_eq!(network_error(&kind.into()), NONE);
        let error = call("catch", 0, 0, 0).unwrap();
        assert_eq!(text(get(error, "@tag")), "http.FetchError.Network");
        assert_eq!(get(get(get(error, "err"), "kind"), "code"), code);
    }
}

#[test]
fn public_fetch_policy_and_empty_trust_stores() {
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "169.254.1.1",
        "192.168.3.4",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fc00::1",
        "ff02::1",
    ] {
        assert!(!public_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
        assert!(public_ip(ip.parse().unwrap()), "{ip}");
    }
    for data in [
        b"".as_slice(),
        b"not a bundle",
        b"-----BEGIN CERTIFICATE-----\nbad",
    ] {
        assert!(certificates(data).is_err());
    }
}
