//! Mapping between the requests of the state machine and HTTP (spec 6, 6.1, 6.4), and an HTTP/1.1
//! codec for a transport that has a TLS connection and no HTTP client.

use crate::types::{Header, Http1Decoded, HttpMethod, HttpRequest, HttpResult};
use courier_core::consts::{WELL_KNOWN_PATH_TBD, WELL_KNOWN_SYNC_PATH_TBD};
use courier_gateway::{Consent, NetError, NetRequest, NetResponse, NetResult, SyncResponse};

const CBOR: &str = "application/cbor";
/// Largest consent body.
const CONSENT_MAX: u32 = 4096;
/// Largest body of a sync response.
pub(crate) const SYNC_MAX: u32 = 256 * 1024;
/// Largest head of a response, and largest trailer section. Usual servers send less than 1 KiB.
const HEAD_MAX: usize = 8 * 1024;
const HEADERS_MAX: usize = 64;
/// Largest number of bytes around the body: heads, interim responses, chunk sizes, trailers. A body
/// of 256 KiB in chunks of 512 bytes has 4 KiB of chunk sizes.
const AROUND_BODY_MAX: usize = 16 * 1024;
/// Largest number of bytes for the TLS handshake of a server with its certificates, and for
/// session tickets. Usual certificate chains have 2 to 6 KiB.
const TLS_MAX: u32 = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Consent,
    Sync,
}

/// Largest number of bytes on the wire for a response with a body of at most `body` bytes. A TLS
/// record has 22 bytes around its content, so a server can use records of 352 bytes or more.
pub(crate) const fn received_max(body: u32) -> u32 {
    body + AROUND_BODY_MAX as u32 + TLS_MAX + (body + AROUND_BODY_MAX as u32) / 16
}

/// `None`: the request does not exist in this version (blob transfer).
pub(crate) fn request(r: &NetRequest, timeout_ms: u32) -> Option<(Kind, HttpRequest)> {
    let header = |name: &str| Header {
        name: name.into(),
        value: CBOR.into(),
    };
    let (kind, name, method, path, headers, body, max) = match r {
        NetRequest::Consent { name } => (
            Kind::Consent,
            name,
            HttpMethod::Get,
            WELL_KNOWN_PATH_TBD,
            vec![header("Accept")],
            Vec::new(),
            CONSENT_MAX,
        ),
        NetRequest::Sync { name, body } => (
            Kind::Sync,
            name,
            HttpMethod::Post,
            WELL_KNOWN_SYNC_PATH_TBD,
            vec![header("Accept"), header("Content-Type")],
            body.encode().ok()?,
            SYNC_MAX,
        ),
        NetRequest::BlobMap { .. } | NetRequest::BlobData { .. } => return None,
    };
    let request = HttpRequest {
        host: name.as_str().into(),
        method,
        path: path.into(),
        headers,
        body,
        max_response_bytes: max,
        max_received_bytes: received_max(max),
        timeout_ms,
    };
    Some((kind, request))
}

/// The same mapping as in `courier-net/src/client.rs`. `max` is `max_response_bytes` of the
/// request: the core does not rely on the adapter for this limit.
pub(crate) fn result(kind: Kind, max: u32, r: HttpResult) -> NetResult {
    let (status, content_type, retry_after, body) = match r {
        HttpResult::Response {
            status,
            content_type,
            retry_after,
            body,
        } => (status, content_type, retry_after, body),
        HttpResult::NoConnection => return Err(NetError::Connect),
        HttpResult::Offline => return Err(NetError::Offline),
        HttpResult::Failed => return Err(NetError::Failed),
    };
    match status {
        200 => {}
        300..=399 if kind == Kind::Consent => return Err(NetError::Connect),
        400 => return Err(NetError::Rejected),
        413 => return Err(NetError::TooLarge),
        429 | 503 => {
            // The form with a date needs a correct clock. The gateway uses its own times then.
            let retry_after_s = retry_after.and_then(|v| v.trim().parse().ok());
            return Err(NetError::Overloaded { retry_after_s });
        }
        _ => return Err(NetError::Failed),
    }
    let cbor = content_type
        .as_deref()
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case(CBOR));
    if !cbor || body.len() > max as usize {
        return Err(NetError::Failed);
    }
    let failed = |_| NetError::Failed;
    match kind {
        Kind::Consent => Consent::decode(&body)
            .map(NetResponse::Consent)
            .map_err(failed),
        Kind::Sync => SyncResponse::decode(&body)
            .map(NetResponse::Sync)
            .map_err(failed),
    }
}

/// Bytes of a request for the counters.
pub(crate) fn request_bytes(r: &HttpRequest) -> u64 {
    encode(r).len() as u64
}

/// Empty if a text of the request has a control character or a space where HTTP does not permit
/// it.
pub(crate) fn encode(r: &HttpRequest) -> Vec<u8> {
    let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
    let value = |s: &str| s.bytes().all(|b| b.is_ascii_graphic() || b == b' ');
    let headers = |h: &Header| token(&h.name) && !h.name.contains(':') && value(&h.value);
    if !token(&r.host) || !token(&r.path) || !r.headers.iter().all(headers) {
        return Vec::new();
    }
    let method = match r.method {
        HttpMethod::Get => "GET",
        HttpMethod::Post => "POST",
    };
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        r.path, r.host
    );
    for h in &r.headers {
        head += &format!("{}: {}\r\n", h.name, h.value);
    }
    if r.method == HttpMethod::Post {
        head += &format!("Content-Length: {}\r\n", r.body.len());
    }
    head += "\r\n";
    let mut out = head.into_bytes();
    if r.method == HttpMethod::Post {
        out.extend(&r.body);
    }
    out
}

/// How the end of a body is found (RFC 9112, Section 6.3).
enum Length {
    Known(usize),
    Chunked,
    Close,
}

struct Head {
    status: u16,
    content_type: Option<String>,
    retry_after: Option<String>,
    length: Length,
}

/// A response that is malformed or not complete at the end of the connection.
struct Bad;

pub(crate) fn decode(received: &[u8], closed: bool, max_body: u32) -> Http1Decoded {
    let result = match response(received, closed, max_body as usize) {
        Ok(Some(r)) => r,
        Ok(None) if !closed => return Http1Decoded::More,
        Ok(None) | Err(Bad) => HttpResult::Failed,
    };
    Http1Decoded::Done { result }
}

/// `Ok(None)`: more bytes are necessary.
fn response(mut b: &[u8], closed: bool, max: usize) -> Result<Option<HttpResult>, Bad> {
    // A server must not make the phone collect bytes without an end.
    if b.len() > AROUND_BODY_MAX.saturating_add(max) {
        return Err(Bad);
    }
    let head = loop {
        let Some((n, head)) = head(b)? else {
            return Ok(None);
        };
        b = &b[n..];
        // Interim responses come before the final one. 101 is not possible without a request.
        match head.status {
            101 => return Err(Bad),
            100..=199 => {}
            _ => break head,
        }
    };
    let body = match head.length {
        _ if matches!(head.status, 204 | 304) => Some(Vec::new()),
        Length::Known(n) if n > max => return Err(Bad),
        Length::Known(n) => b.get(..n).map(<[u8]>::to_vec),
        Length::Chunked => chunked(b, max)?,
        Length::Close if b.len() > max => return Err(Bad),
        Length::Close => closed.then(|| b.to_vec()),
    };
    Ok(body.map(|body| HttpResult::Response {
        status: head.status,
        content_type: head.content_type,
        retry_after: head.retry_after,
        body,
    }))
}

/// The head of one response and its length in bytes.
fn head(b: &[u8]) -> Result<Option<(usize, Head)>, Bad> {
    let mut headers = [httparse::EMPTY_HEADER; HEADERS_MAX];
    let mut r = httparse::Response::new(&mut headers);
    let n = match r.parse(&b[..b.len().min(HEAD_MAX)]).map_err(|_| Bad)? {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial if b.len() >= HEAD_MAX => return Err(Bad),
        httparse::Status::Partial => return Ok(None),
    };
    let text = |v: &[u8]| std::str::from_utf8(v).ok().map(|v| v.trim().to_owned());
    let mut head = Head {
        status: r.code.ok_or(Bad)?,
        content_type: None,
        retry_after: None,
        length: Length::Close,
    };
    let mut length = None;
    let mut is_chunked = false;
    for h in r.headers.iter() {
        let is = |name: &str| h.name.eq_ignore_ascii_case(name);
        if is("content-type") {
            head.content_type = text(h.value);
        } else if is("retry-after") {
            head.retry_after = text(h.value);
        } else if is("content-length") {
            let v = text(h.value).ok_or(Bad)?;
            if v.is_empty() || !v.bytes().all(|c| c.is_ascii_digit()) {
                return Err(Bad);
            }
            let v: usize = v.parse().map_err(|_| Bad)?;
            if length.is_some_and(|l| l != v) {
                return Err(Bad);
            }
            length = Some(v);
        } else if is("transfer-encoding") {
            // The request permits no other coding.
            if is_chunked || !text(h.value).is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
                return Err(Bad);
            }
            is_chunked = true;
        }
    }
    head.length = match (length, is_chunked) {
        (Some(_), true) => return Err(Bad),
        (Some(n), false) => Length::Known(n),
        (None, true) => Length::Chunked,
        (None, false) => Length::Close,
    };
    Ok(Some((n, head)))
}

fn chunked(mut b: &[u8], max: usize) -> Result<Option<Vec<u8>>, Bad> {
    let mut out = Vec::new();
    loop {
        // A size line has extensions that a peer can make as long as it wants.
        let line = &b[..b.len().min(HEAD_MAX)];
        let (n, size) = match httparse::parse_chunk_size(line).map_err(|_| Bad)? {
            httparse::Status::Complete(v) => v,
            httparse::Status::Partial if b.len() >= HEAD_MAX => return Err(Bad),
            httparse::Status::Partial => return Ok(None),
        };
        b = &b[n..];
        if size == 0 {
            break;
        }
        let size = usize::try_from(size).map_err(|_| Bad)?;
        if size > max - out.len() {
            return Err(Bad);
        }
        let Some((data, rest)) = b.split_at_checked(size) else {
            return Ok(None);
        };
        out.extend(data);
        match rest {
            [b'\r', b'\n', rest @ ..] => b = rest,
            [] | [b'\r'] => return Ok(None),
            _ => return Err(Bad),
        }
    }
    // The trailer section has no use here. It ends with an empty line.
    let mut trailers = [httparse::EMPTY_HEADER; HEADERS_MAX];
    match httparse::parse_headers(&b[..b.len().min(HEAD_MAX)], &mut trailers).map_err(|_| Bad)? {
        httparse::Status::Complete(_) => Ok(Some(out)),
        httparse::Status::Partial if b.len() >= HEAD_MAX => Err(Bad),
        httparse::Status::Partial => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use courier_gateway::{ServerName, SyncRequest};

    fn name() -> ServerName {
        ServerName::new("iot.example.com").unwrap()
    }
    fn consent() -> Consent {
        Consent {
            versions: vec![1],
            name: name(),
            validity: None,
            blobs: false,
        }
    }
    fn response(status: u16, content_type: &str, body: Vec<u8>) -> HttpResult {
        HttpResult::Response {
            status,
            content_type: Some(content_type.into()),
            retry_after: None,
            body,
        }
    }

    #[test]
    fn requests() {
        let (kind, r) = request(&NetRequest::Consent { name: name() }, 30_000).unwrap();
        assert_eq!(kind, Kind::Consent);
        assert_eq!(
            String::from_utf8(encode(&r)).unwrap(),
            "GET /.well-known/courier HTTP/1.1\r\nHost: iot.example.com\r\n\
             Connection: close\r\nAccept: application/cbor\r\n\r\n"
        );
        assert_eq!((r.max_response_bytes, r.timeout_ms), (4096, 30_000));
        let body = SyncRequest::default();
        let bytes = body.encode().unwrap();
        let sync = NetRequest::Sync { name: name(), body };
        let (kind, r) = request(&sync, 1).unwrap();
        assert_eq!((kind, r.max_response_bytes), (Kind::Sync, 262_144));
        let head = format!(
            "POST /.well-known/courier/sync HTTP/1.1\r\nHost: iot.example.com\r\n\
             Connection: close\r\nAccept: application/cbor\r\n\
             Content-Type: application/cbor\r\nContent-Length: {}\r\n\r\n",
            bytes.len()
        );
        assert_eq!(encode(&r), [head.as_bytes(), &bytes].concat());
        let blob = NetRequest::BlobMap {
            name: name(),
            blob_id: [0; 16],
        };
        assert!(request(&blob, 1).is_none());
        // A text with a line break cannot add a header.
        let bad = |f: fn(&mut HttpRequest)| {
            let mut r = r.clone();
            f(&mut r);
            assert!(encode(&r).is_empty());
        };
        bad(|r| r.host = "a.example\r\nX: y".into());
        bad(|r| r.path = "/a b".into());
        bad(|r| r.headers[0].value = "a\nb".into());
        bad(|r| r.headers[0].name = "a:b".into());
        bad(|r| r.host = String::new());
    }

    /// The table of docs/design.md, Section 6.3.
    #[test]
    fn results() {
        use HttpResult as H;
        let ok = consent().encode().unwrap();
        let c = |r| result(Kind::Consent, CONSENT_MAX, r);
        let s = |r| result(Kind::Sync, SYNC_MAX, r);
        assert_eq!(
            c(response(200, "application/CBOR; x=y", ok.clone())),
            Ok(NetResponse::Consent(consent()))
        );
        let sync = SyncResponse::default().encode().unwrap();
        assert_eq!(
            s(response(200, CBOR, sync.clone())),
            Ok(NetResponse::Sync(SyncResponse::default()))
        );
        assert_eq!(c(response(302, CBOR, vec![])), Err(NetError::Connect));
        assert_eq!(s(response(302, CBOR, vec![])), Err(NetError::Failed));
        assert_eq!(s(response(400, CBOR, vec![])), Err(NetError::Rejected));
        assert_eq!(s(response(413, CBOR, vec![])), Err(NetError::TooLarge));
        for (value, retry_after_s) in [
            (Some(" 120 "), Some(120)),
            (Some("Fri, 25 Dec 2026 10:00:00 GMT"), None),
            (Some("-1"), None),
            (Some("99999999999"), None),
            (None, None),
        ] {
            for status in [429, 503] {
                let r = H::Response {
                    status,
                    content_type: None,
                    retry_after: value.map(Into::into),
                    body: vec![],
                };
                assert_eq!(s(r), Err(NetError::Overloaded { retry_after_s }));
            }
        }
        assert_eq!(s(H::NoConnection), Err(NetError::Connect));
        assert_eq!(s(H::Offline), Err(NetError::Offline));
        assert_eq!(s(H::Failed), Err(NetError::Failed));
        for status in [0, 100, 201, 204, 206, 404, 500, 65535] {
            assert_eq!(
                s(response(status, CBOR, sync.clone())),
                Err(NetError::Failed)
            );
        }
        // Wrong type, no type, wrong content, body above the limit.
        assert_eq!(
            c(response(200, "text/html", ok.clone())),
            Err(NetError::Failed)
        );
        let untyped = H::Response {
            status: 200,
            content_type: None,
            retry_after: None,
            body: ok.clone(),
        };
        assert_eq!(c(untyped), Err(NetError::Failed));
        assert_eq!(c(response(200, CBOR, vec![0xff; 9])), Err(NetError::Failed));
        assert_eq!(s(response(200, CBOR, ok.clone())), Err(NetError::Failed));
        let short = ok.len() as u32 - 1;
        assert_eq!(
            result(Kind::Consent, short, response(200, CBOR, ok)),
            Err(NetError::Failed)
        );
    }

    fn done(b: &[u8], closed: bool) -> Option<(u16, Vec<u8>)> {
        match decode(b, closed, 20) {
            Http1Decoded::More => None,
            Http1Decoded::Done {
                result: HttpResult::Response { status, body, .. },
            } => Some((status, body)),
            Http1Decoded::Done { result } => {
                assert_eq!(result, HttpResult::Failed);
                Some((0, vec![]))
            }
        }
    }
    const BAD: Option<(u16, Vec<u8>)> = Some((0, Vec::new()));

    #[test]
    fn http1_complete_at_the_last_byte_only() {
        let cases: [&[u8]; 6] = [
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\ncontent-type: a/b\r\n\r\nhello",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n2;x=y\r\nhe\r\n3\r\nllo\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\nA: b\r\n\r\n",
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 E\r\nLink: x\r\n\r\nHTTP/1.1 200\r\nContent-Length: 5\r\n\r\nhello",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\nhello",
            b"HTTP/1.0 200 OK\r\nContent-Length:  5 \r\n\r\nhello",
        ];
        for b in cases {
            for n in 0..b.len() {
                assert_eq!(done(&b[..n], false), None, "{n}");
                assert_eq!(done(&b[..n], true), BAD, "{n}");
            }
            assert_eq!(done(b, false), Some((200, b"hello".to_vec())));
            // Bytes after the response have no meaning.
            assert_eq!(done(&[b, b"HTTP"].concat(), true).unwrap().0, 200);
        }
        let close = b"HTTP/1.1 200 OK\r\n\r\nhello";
        assert_eq!(done(close, false), None);
        assert_eq!(done(close, true), Some((200, b"hello".to_vec())));
        for empty in ["204 No Content", "304 Not Modified"] {
            let b = format!("HTTP/1.1 {empty}\r\nContent-Length: 9\r\n\r\n");
            assert!(done(b.as_bytes(), false).unwrap().1.is_empty());
        }
    }

    #[test]
    fn http1_malformed_or_too_long() {
        for b in [
            "HTTP/2 200 OK\r\n\r\n",
            "SSH-2.0-x\r\n",
            "HTTP/1.1 2000 OK\r\n\r\n",
            "HTTP/1.1 101 Switch\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 21\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: +5\r\n\r\nhello",
            "HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nx\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n15\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhello",
            "HTTP/1.1 200 OK\r\n\r\n123456789012345678901",
        ] {
            assert_eq!(done(b.as_bytes(), false), BAD, "{b}");
        }
        // Heads, chunk extensions and trailers without an end.
        let long = "a".repeat(HEAD_MAX);
        for b in [
            format!("HTTP/1.1 200 OK\r\nX: {long}"),
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;{long}"),
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX: {long}"),
            "HTTP/1.1 100 C\r\n\r\n".repeat(3000) + "HTTP/1.1 200 OK\r\nX: " + &long,
            format!(
                "HTTP/1.1 200 OK\r\n{}\r\n",
                "X: y\r\n".repeat(HEADERS_MAX + 1)
            ),
        ] {
            assert_eq!(done(b.as_bytes(), false), BAD);
        }
    }

    /// Chunk sizes and extensions cannot fill more than the bytes around the body.
    #[test]
    fn http1_size_on_the_wire() {
        let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        let padded = |chunks: usize| {
            let chunk = format!("1;{}\r\na\r\n", "x".repeat(1000));
            [head, &chunk.repeat(chunks), "0\r\n\r\n"].concat()
        };
        assert_eq!(done(padded(15).as_bytes(), false).unwrap().0, 200);
        assert_eq!(done(padded(17).as_bytes(), false), BAD);
        let small = head.to_owned() + "200\r\n";
        assert_eq!(done(small.as_bytes(), false), BAD);
        // The largest body in small chunks.
        let max = SYNC_MAX as usize;
        let chunk = format!("200\r\n{}\r\n", "a".repeat(512));
        let all = head.to_owned() + &chunk.repeat(max / 512) + "0\r\n\r\n";
        let Http1Decoded::Done {
            result: HttpResult::Response { body, .. },
        } = decode(all.as_bytes(), false, SYNC_MAX)
        else {
            panic!("refused")
        };
        assert_eq!(body.len(), max);
        assert!(all.len() < received_max(SYNC_MAX) as usize);
    }

    #[test]
    fn http1_random_input() {
        let seeds: [&[u8]; 3] = [
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
            b"",
        ];
        let mut x = 7u64;
        let mut next = || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as usize
        };
        for i in 0..100_000 {
            let mut b = seeds[i % 3].to_vec();
            for _ in 0..next() % 4 {
                let at = next() % (b.len() + 1);
                b.insert(at, next() as u8);
            }
            if let Http1Decoded::Done {
                result: HttpResult::Response { body, .. },
            } = decode(&b, next() % 2 == 0, 20)
            {
                assert!(body.len() <= 20);
            }
        }
    }
}
