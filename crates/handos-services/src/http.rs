//! HTTP requests for scripts.
//!
//! Hosts are what the user grants, so a redirect is followed only when it stays on the same one.
//! Messages name the host and never the whole address: its query may hold a key.

use std::{
    net::Ipv6Addr,
    time::{Duration, Instant},
};

use handos_model::{ApiError, Code, event::Reply, service::HttpRequest};
use ureq::{
    Agent,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri, header},
};

use crate::{jobs::timed_out, sync::Abort};

const MAX_BODY: u64 = 16 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;
// Shutdown can interrupt a registered socket, but not a system lookup or an in-progress connect.
const SETUP_TIMEOUT: Duration = Duration::from_secs(2);

pub fn run(request: HttpRequest, abort: &Abort, deadline: Instant) -> Result<Reply, ApiError> {
    // At trace level ureq can print complete request paths and response locations. Keep its
    // library diagnostics out of the daemon's subscriber; our errors report the phase safely.
    tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
        request_loop(request, abort, deadline)
    })
}

fn request_loop(request: HttpRequest, abort: &Abort, deadline: Instant) -> Result<Reply, ApiError> {
    let mut uri = parse_url(&request.url)?;
    let mut method = parse_method(&request.method)?;
    let mut headers = parse_headers(&request.headers)?;
    let mut body = request.body;

    let agent: Agent = Agent::config_builder()
        .proxy(None)
        .timeout_resolve(Some(SETUP_TIMEOUT))
        .timeout_connect(Some(SETUP_TIMEOUT))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .user_agent("handos")
        .build()
        .into();
    let interrupt = agent.clone();
    abort.on_abort(move || interrupt.shutdown());

    let mut redirects = 0;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || abort.aborted() {
            return Err(timed_out(request.timeout));
        }
        let failed = |err: ureq::Error| {
            if Instant::now() >= deadline {
                timed_out(request.timeout)
            } else {
                failure(&uri, request.timeout, err)
            }
        };

        let mut next = Request::new(());
        *next.method_mut() = method.clone();
        *next.uri_mut() = uri.clone();
        *next.headers_mut() = headers.clone();
        let next = agent
            .configure_request(next)
            .timeout_global(Some(left))
            .build();
        // Servers expect `content-length: 0` from a method that usually has a body.
        let has_body = !body.is_empty()
            || method == Method::POST
            || method == Method::PUT
            || method == Method::PATCH;
        let mut response = if has_body {
            agent.run(next.map(|()| body.as_slice()))
        } else {
            agent.run(next)
        }
        .map_err(failed)?;

        let status = response.status();
        if redirects < MAX_REDIRECTS
            && let Some(target) = redirect(&uri, status, response.headers())
        {
            redirects += 1;
            // What browsers do: only 307 and 308 repeat the request as it was.
            let as_get = status == StatusCode::SEE_OTHER && method != Method::HEAD
                || matches!(status, StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND)
                    && method == Method::POST;
            if as_get {
                method = Method::GET;
                body.clear();
                headers.remove(header::CONTENT_TYPE);
            }
            uri = target;
            continue;
        }

        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                (name.as_str().to_owned(), value)
            })
            .collect();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(failed)?;
        return Ok(Reply::Http {
            status: status.as_u16(),
            headers,
            body,
        });
    }
}

fn failure(uri: &Uri, timeout: Duration, err: ureq::Error) -> ApiError {
    let host = uri.host().unwrap_or_default();
    let reason = match err {
        ureq::Error::Timeout(ureq::Timeout::Resolve) => "the name lookup timed out".into(),
        ureq::Error::Timeout(ureq::Timeout::Connect) => "the connection attempt timed out".into(),
        ureq::Error::Timeout(_) => return timed_out(timeout),
        ureq::Error::BodyExceedsLimit(_) => {
            format!("the answer is larger than {} MiB", MAX_BODY >> 20)
        }
        ureq::Error::BadUri(_) => "the address is not valid".into(),
        ureq::Error::HostNotFound => "the host could not be resolved".into(),
        ureq::Error::Io(err) => format!("network I/O failed ({})", err.kind()),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "the TLS handshake failed".into(),
        ureq::Error::Protocol(_) => "the server sent an invalid HTTP response".into(),
        _ => "the HTTP transfer failed".into(),
    };
    ApiError::new(Code::HttpError, format!("{host}: {reason}"))
}

fn parse_url(url: &str) -> Result<Uri, ApiError> {
    let uri: Uri = escape(url)
        .parse()
        .map_err(|_| ApiError::invalid("`url` is not a valid address"))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(ApiError::invalid(
            "`url` must start with http:// or https://",
        ));
    }
    if uri.host().is_none_or(str::is_empty) {
        return Err(ApiError::invalid("`url` has no host"));
    }
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) {
        return Err(ApiError::invalid(
            "`url` must not hold a user name or password; send an `authorization` header",
        ));
    }
    if !has_plain_authority(&uri) {
        return Err(ApiError::invalid("`url` has an invalid host or port"));
    }
    Ok(uri)
}

fn parse_method(method: &str) -> Result<Method, ApiError> {
    let method = Method::from_bytes(method.to_ascii_uppercase().as_bytes())
        .map_err(|_| ApiError::invalid("`method` is not a valid HTTP method"))?;
    if method == Method::CONNECT {
        return Err(ApiError::invalid("the method CONNECT is not supported"));
    }
    Ok(method)
}

fn parse_headers(headers: &[(String, String)]) -> Result<HeaderMap, ApiError> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ApiError::invalid("the request has an invalid header name"))?;
        // `Host` could reach a host nobody granted through the server of a granted one.
        if [
            header::HOST,
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
            header::CONNECTION,
        ]
        .contains(&name)
        {
            return Err(ApiError::invalid(format!(
                "the header `{name}` is set by handOs"
            )));
        }
        // The value stays out of the message: it is often a key.
        let value = HeaderValue::from_str(value)
            .map_err(|_| ApiError::invalid("the request has an invalid header value"))?;
        map.append(name, value);
    }
    Ok(map)
}

/// Where a response sends the request, if that is a place it may go to.
fn redirect(from: &Uri, status: StatusCode, headers: &HeaderMap) -> Option<Uri> {
    if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = headers.get(header::LOCATION)?;
    let target = resolve(from, std::str::from_utf8(location.as_bytes()).ok()?)?;
    let same_host = from.host()?.eq_ignore_ascii_case(target.host()?);
    let same_origin = from.scheme() == target.scheme() && port(from) == port(&target);
    let upgrade = from.scheme_str() == Some("http") && target.scheme_str() == Some("https");
    (same_host && has_plain_authority(&target) && (same_origin || upgrade)).then_some(target)
}

/// Whether the address names a host and at most a port that exists. The parser also lets user
/// names and ports like 99999 pass.
fn has_plain_authority(uri: &Uri) -> bool {
    let Some(authority) = uri.authority() else {
        return false;
    };
    let host = authority.host();
    let valid_host = if let Some(ip) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        ip.parse::<Ipv6Addr>().is_ok()
    } else {
        !host.is_empty()
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
    };
    let suffix = authority.as_str().strip_prefix(host);
    valid_host
        && suffix.is_some_and(|suffix| {
            suffix.is_empty()
                || suffix.strip_prefix(':').is_some_and(|port| {
                    !port.is_empty()
                        && port.bytes().all(|c| c.is_ascii_digit())
                        && authority.port_u16().is_some_and(|port| port != 0)
                })
        })
}

fn port(uri: &Uri) -> u16 {
    uri.port_u16().unwrap_or(match uri.scheme_str() {
        Some("https") => 443,
        _ => 80,
    })
}

/// Resolves a `Location` against the address it came from (RFC 3986, 5.2).
fn resolve(base: &Uri, location: &str) -> Option<Uri> {
    let location = escape(location.trim());
    let location = location.split('#').next().unwrap_or_default();
    let scheme = base.scheme_str()?;
    let authority = base.authority()?.as_str();
    let has_scheme = location
        .split_once(':')
        .is_some_and(|(before, _)| !before.is_empty() && !before.contains(['/', '?']));
    let absolute = if has_scheme {
        location.to_owned()
    } else if location.starts_with("//") {
        format!("{scheme}:{location}")
    } else if location.is_empty() {
        base.to_string()
    } else if location.starts_with('?') {
        format!("{scheme}://{authority}{}{location}", base.path())
    } else {
        let (path, query) = match location.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (location, None),
        };
        let path = if path.starts_with('/') {
            without_dots(path)
        } else {
            let directory = base.path().rsplit_once('/').map_or("", |(dir, _)| dir);
            without_dots(&format!("{directory}/{path}"))
        };
        let query = query.map(|query| format!("?{query}")).unwrap_or_default();
        format!("{scheme}://{authority}{path}{query}")
    };
    let uri: Uri = absolute.parse().ok()?;
    matches!(uri.scheme_str(), Some("http" | "https")).then_some(uri)
}

fn without_dots(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        match segment {
            "." => {}
            ".." => {
                kept.pop();
            }
            segment => {
                kept.push(segment);
                continue;
            }
        }
        if last {
            kept.push("");
        }
    }
    format!("/{}", kept.join("/"))
}

/// Percent-encodes what may not stand in an address but is often written there: spaces and
/// letters beyond ASCII.
fn escape(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for byte in url.trim().bytes() {
        if byte.is_ascii_graphic() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        sync::{Arc, Mutex, mpsc},
        thread,
        time::Duration,
    };

    use super::*;
    use crate::sync::lock;

    #[derive(Clone, Debug, Default)]
    struct Seen {
        line: String,
        headers: String,
        body: Vec<u8>,
    }

    /// Answers every connection with what `answer` makes of the request.
    fn serve(
        answer: impl Fn(&Seen, u16) -> Vec<u8> + Send + 'static,
    ) -> (u16, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let seen = log.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let request = read_request(&mut stream);
                lock(&seen).push(request.clone());
                let _ = stream.write_all(&answer(&request, port));
            }
        });
        (port, log)
    }

    fn read_request(stream: &mut TcpStream) -> Seen {
        let mut reader = BufReader::new(stream);
        let mut seen = Seen::default();
        let _ = reader.read_line(&mut seen.line);
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) <= 2 {
                break;
            }
            let line = line.to_ascii_lowercase();
            if let Some(value) = line.strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            seen.headers.push_str(&line);
        }
        seen.body = vec![0; length];
        let _ = reader.read_exact(&mut seen.body);
        seen
    }

    fn page(status: &str, headers: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn request(url: &str) -> HttpRequest {
        HttpRequest {
            url: url.into(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: Duration::from_secs(10),
        }
    }

    fn send(request: HttpRequest) -> Result<(u16, String), ApiError> {
        let deadline = Instant::now() + request.timeout;
        match run(request, &Abort::default(), deadline)? {
            Reply::Http { status, body, .. } => {
                Ok((status, String::from_utf8_lossy(&body).into_owned()))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_request_arrives_as_written_and_the_answer_comes_back() {
        let (port, log) = serve(|_, _| page("201 Created", "x-Thing: a\r\n", "made"));
        let reply = run(
            HttpRequest {
                method: "post".into(),
                headers: vec![("Authorization".into(), "Bearer k".into())],
                body: b"{}".to_vec(),
                ..request(&format!("http://127.0.0.1:{port}/a b?q=é"))
            },
            &Abort::default(),
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap();
        let Reply::Http {
            status,
            headers,
            body,
        } = reply
        else {
            panic!()
        };
        assert_eq!((status, body.as_slice()), (201, &b"made"[..]));
        assert!(headers.contains(&("x-thing".into(), "a".into())));
        let seen = lock(&log)[0].clone();
        assert_eq!(seen.line, "POST /a%20b?q=%C3%A9 HTTP/1.1\r\n");
        assert!(seen.headers.contains("authorization: bearer k"));
        assert_eq!(seen.body, b"{}");
    }

    #[test]
    fn every_status_is_a_result() {
        let (port, _) = serve(|_, _| page("503 Busy", "", "later"));
        let answer = send(request(&format!("http://127.0.0.1:{port}/")));
        assert_eq!(answer.unwrap(), (503, "later".into()));
    }

    #[test]
    fn redirects_on_the_same_host_are_followed_and_keep_the_headers() {
        let (port, log) = serve(|seen, port| match seen.line.split(' ').nth(1) {
            Some("/a/one") => page("302 Found", "location: ../two?x=1\r\n", ""),
            Some("/two?x=1") => {
                let there = format!("location: http://127.0.0.1:{port}/end\r\n");
                page("307 Again", &there, "")
            }
            _ => page("200 OK", "", "arrived"),
        });
        let answer = send(HttpRequest {
            method: "POST".into(),
            headers: vec![("x-key".into(), "k".into())],
            body: b"data".to_vec(),
            ..request(&format!("http://127.0.0.1:{port}/a/one"))
        });
        assert_eq!(answer.unwrap(), (200, "arrived".into()));
        let log = lock(&log);
        assert_eq!(
            log[1].line, "GET /two?x=1 HTTP/1.1\r\n",
            "a POST becomes a GET"
        );
        assert!(log[1].body.is_empty());
        assert!(log[2].headers.contains("x-key: k"));
    }

    #[test]
    fn a_redirect_to_another_host_or_port_is_returned_as_it_is() {
        let (other, visits) = serve(|_, _| page("200 OK", "", "secret place"));
        for target in [
            format!("http://127.0.0.1:{other}/"),
            format!("http://localhost:{other}/"),
            "//example.invalid/".to_owned(),
            "file:///etc/passwd".to_owned(),
        ] {
            let (port, _) =
                serve(move |_, _| page("302 Found", &format!("location: {target}\r\n"), "moved"));
            let answer = send(request(&format!("http://127.0.0.1:{port}/")));
            assert_eq!(answer.unwrap(), (302, "moved".into()));
        }
        assert!(lock(&visits).is_empty());
    }

    #[test]
    fn the_sixth_redirect_is_returned() {
        let (port, log) = serve(|_, _| page("302 Found", "location: /again\r\n", ""));
        let answer = send(request(&format!("http://127.0.0.1:{port}/")));
        assert_eq!(answer.unwrap().0, 302);
        assert_eq!(lock(&log).len(), 6);
    }

    #[test]
    fn https_on_the_same_host_is_an_allowed_upgrade_and_the_way_back_is_not() {
        let headers = |to: &str| {
            let mut map = HeaderMap::new();
            map.insert(header::LOCATION, to.parse().unwrap());
            map
        };
        let plain: Uri = "http://example.com/x".parse().unwrap();
        let safe: Uri = "https://example.com/x".parse().unwrap();
        let go = |from: &Uri, to: &str| redirect(from, StatusCode::FOUND, &headers(to));
        assert!(go(&plain, "https://EXAMPLE.com/x").is_some());
        assert!(go(&plain, "http://example.com:80/y").is_some());
        assert!(go(&safe, "http://example.com/x").is_none());
        assert!(go(&safe, "https://user@example.com/x").is_none());
        assert!(go(&safe, "https://example.com.evil.net/").is_none());
        assert!(redirect(&safe, StatusCode::NOT_MODIFIED, &headers("/")).is_none());
    }

    #[test]
    fn odd_absolute_locations_cannot_change_the_destination() {
        let from: Uri = "https://Example.test:443/a".parse().unwrap();
        for location in [
            "https://example.test:0/a",
            "https://example.test:99999/a",
            "https://example.test:444/a",
            "https://example.test:/a",
            "https://example.test./a",
            "https://example.test@other.test/a",
            "https://other.test@example.test/a",
            "https://example.test%40other.test/a",
            "https://example.test\\@other.test/a",
            "https:///other.test/a",
            "//other.test:443/a",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::LOCATION, location.parse().unwrap());
            assert!(
                redirect(&from, StatusCode::FOUND, &headers).is_none(),
                "{location}"
            );
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::LOCATION, "HTTPS://example.TEST/b".parse().unwrap());
        assert_eq!(
            redirect(&from, StatusCode::FOUND, &headers).unwrap().path(),
            "/b"
        );
    }

    #[test]
    fn locations_resolve_like_in_a_browser() {
        let base: Uri = "http://h:81/a/b/c?q".parse().unwrap();
        for (location, expected) in [
            ("d", "http://h:81/a/b/d"),
            ("./d/", "http://h:81/a/b/d/"),
            ("../../../d", "http://h:81/d"),
            ("..", "http://h:81/a/"),
            ("/x/./y#part", "http://h:81/x/y"),
            ("?z=a:b", "http://h:81/a/b/c?z=a:b"),
            ("//i/x", "http://i/x"),
            ("https://i/", "https://i/"),
        ] {
            assert_eq!(resolve(&base, location).unwrap().to_string(), expected);
        }
        assert!(resolve(&base, "javascript:alert(1)").is_none());
    }

    #[test]
    fn a_body_over_the_limit_is_an_error_and_one_at_the_limit_is_not() {
        let (port, _) = serve(|seen, _| {
            let extra = usize::from(seen.line.contains("/more"));
            page("200 OK", "", &"x".repeat(MAX_BODY as usize + extra))
        });
        let fits = send(request(&format!("http://127.0.0.1:{port}/fits"))).unwrap();
        assert_eq!(fits.1.len(), MAX_BODY as usize);
        let err = send(request(&format!("http://127.0.0.1:{port}/more"))).unwrap_err();
        assert_eq!(err.code, Code::HttpError);
        assert!(err.message.contains("16 MiB"), "{err}");
    }

    #[test]
    fn a_chunked_body_cannot_exceed_the_cap_without_a_content_length() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            read_request(&mut socket);
            let mut send = || -> std::io::Result<()> {
                socket.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")?;
                let chunk = vec![b'x'; 1024 * 1024];
                for _ in 0..17 {
                    socket.write_all(b"100000\r\n")?;
                    socket.write_all(&chunk)?;
                    socket.write_all(b"\r\n")?;
                }
                socket.write_all(b"0\r\n\r\n")
            };
            let _ = send();
        });
        let err = send(request(&format!("http://127.0.0.1:{port}/"))).unwrap_err();
        server.join().unwrap();
        assert_eq!(err.code, Code::HttpError);
        assert!(err.message.contains("16 MiB"));
    }

    #[test]
    fn a_silent_server_is_a_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let err = send(HttpRequest {
            timeout: Duration::from_millis(80),
            ..request(&format!("http://127.0.0.1:{port}/"))
        })
        .unwrap_err();
        assert_eq!(err.code, Code::Timeout);
    }

    #[test]
    fn an_abort_closes_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let abort = Arc::new(Abort::default());
        let (tx, rx) = mpsc::channel();
        let worker = abort.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            let _ = tx.send(run(
                request(&format!("http://127.0.0.1:{port}/")),
                &worker,
                deadline,
            ));
        });
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        abort.abort();
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_err());
        assert_eq!(
            stream.read(&mut [0; 8]).unwrap(),
            0,
            "the peer sees the end"
        );
    }

    #[test]
    fn a_refused_connection_is_an_http_error_that_names_the_host_only() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let err = send(request(&format!("http://127.0.0.1:{port}/?key=hunter2"))).unwrap_err();
        assert_eq!(err.code, Code::HttpError);
        assert!(err.message.contains("127.0.0.1"));
        assert!(!err.message.contains("hunter2"));
    }

    #[test]
    fn bad_requests_are_refused_before_anything_is_sent() {
        for url in [
            "",
            "ftp://h/",
            "/path",
            "http://",
            "http://u:p@h/",
            "http://h:99999/",
        ] {
            assert_eq!(
                send(request(url)).unwrap_err().code,
                Code::InvalidArgument,
                "{url}"
            );
        }
        for (name, value) in [
            ("Host", "other"),
            ("content-length", "5"),
            ("a b", "x"),
            ("x", "a\nb"),
        ] {
            let err = send(HttpRequest {
                headers: vec![(name.into(), value.into())],
                ..request("http://127.0.0.1:1/")
            })
            .unwrap_err();
            assert_eq!(err.code, Code::InvalidArgument, "{name}");
        }
    }
}
