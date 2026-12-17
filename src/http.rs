use crate::ingest;
use crate::model::Config;
use crate::store;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

pub fn serve(address: &str, store_path: &Path) -> Result<(), String> {
    serve_with_config(address, store_path, &Config::default())
}

pub fn serve_with_config(address: &str, store_path: &Path, config: &Config) -> Result<(), String> {
    let listener = TcpListener::bind(address).map_err(|error| error.to_string())?;
    println!("listening on http://{address} POST /v1/traces GET /health");
    for incoming in listener.incoming() {
        let stream = incoming.map_err(|error| error.to_string())?;
        if let Err(error) = handle(stream, store_path, config) {
            eprintln!("collector request failed: {error}");
        }
    }
    Ok(())
}

pub fn check_health(url: &str) -> Result<serde_json::Value, String> {
    if url.starts_with("https://") {
        let output = std::process::Command::new("curl")
            .args(["--silent", "--show-error", "--fail", "--max-time", "10"])
            .arg(url)
            .output()
            .map_err(|error| format!("HTTPS health check requires curl: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into());
        }
        return serde_json::from_slice(&output.stdout).map_err(|error| error.to_string());
    }
    let url = url
        .strip_prefix("http://")
        .ok_or("health URL must use http")?;
    let (authority, path) = match url.split_once('/') {
        Some((authority, path)) => (authority.to_string(), format!("/{path}")),
        None => (url.to_string(), "/health".into()),
    };
    let bracketed_port = authority
        .strip_prefix('[')
        .and_then(|value| value.split_once("]:"))
        .is_some();
    let has_port = bracketed_port || authority.bytes().filter(|byte| *byte == b':').count() == 1;
    let address = if has_port {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let resolved = address
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .next()
        .ok_or_else(|| format!("health URL host has no address: {authority}"))?;
    let mut stream = TcpStream::connect_timeout(&resolved, Duration::from_secs(10))
        .map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|error| error.to_string())?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|error| error.to_string())?;
    let header_end = find_header_end(&response).ok_or("invalid health response")?;
    let headers =
        std::str::from_utf8(&response[..header_end]).map_err(|error| error.to_string())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or("health response has no status")?;
    if status != "200" {
        return Err(format!("collector health returned HTTP {status}"));
    }
    serde_json::from_slice(&response[header_end + 4..]).map_err(|error| error.to_string())
}

fn handle(mut stream: TcpStream, store_path: &Path, config: &Config) -> Result<(), String> {
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .map_err(|error| error.to_string())?;
    let mut request = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let read = stream
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
        if let Some(header_end) = find_header_end(&request) {
            let length = content_length(&request[..header_end])?;
            if length > MAX_REQUEST_BYTES {
                return Err("request body exceeds 16 MiB limit".into());
            }
            if request.len() >= header_end + 4 + length {
                break;
            }
        }
        if request.len() > MAX_REQUEST_BYTES + 64 * 1024 {
            return Err("request headers exceed size limit".into());
        }
    }
    let header_end = find_header_end(&request).ok_or("incomplete HTTP request")?;
    let headers = &request[..header_end];
    let body_start = header_end + 4;
    let body_length = content_length(headers)?;
    let body_end = body_start
        .checked_add(body_length)
        .ok_or("invalid Content-Length")?;
    if body_end > request.len() {
        return Err("incomplete HTTP body".into());
    }
    let body = &request[body_start..body_end];
    let first_line = std::str::from_utf8(headers)
        .map_err(|error| error.to_string())?
        .lines()
        .next()
        .unwrap_or_default();
    let mut request_line = first_line.split_whitespace();
    let method = request_line.next().unwrap_or_default();
    let target = request_line.next().unwrap_or_default();
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    if method == "GET" && matches!(path, "/health" | "/healthz") {
        return respond(
            &mut stream,
            200,
            json!({"status":"ok","collector":"agent-golden-eval"}),
        );
    }
    if method != "POST" || path != "/v1/traces" {
        return respond_with_reason(&mut stream, 404, "Not Found", json!({"error":"not found"}));
    }
    match ingest::parse_input(body) {
        Ok(runs) => {
            let added = store::append(store_path, &runs)?;
            store::purge(store_path, config.retention_days)?;
            store::enforce_cap(store_path, config)?;
            respond(&mut stream, 202, json!({"accepted":added}))
        }
        Err(error) => respond(&mut stream, 400, json!({"error":error})),
    }
}

fn find_header_end(request: &[u8]) -> Option<usize> {
    request.windows(4).position(|window| window == b"\r\n\r\n")
}

fn content_length(headers: &[u8]) -> Result<usize, String> {
    let headers = std::str::from_utf8(headers).map_err(|error| error.to_string())?;
    headers
        .lines()
        .find_map(|line| {
            line.split_once(':').and_then(|(name, value)| {
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>())
            })
        })
        .unwrap_or(Ok(0))
        .map_err(|error| error.to_string())
}

fn respond(stream: &mut TcpStream, status: u16, body: serde_json::Value) -> Result<(), String> {
    let reason = if status == 202 {
        "Accepted"
    } else if status == 200 {
        "OK"
    } else if status == 400 {
        "Bad Request"
    } else {
        "Not Found"
    };
    respond_with_reason(stream, status, reason, body)
}

fn respond_with_reason(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: serde_json::Value,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|error| error.to_string())?;
    stream.write_all(&bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn local_collector_accepts_health_and_otlp() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!("target-http-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn({
            let root = root.clone();
            move || {
                let config = Config::default();
                for _ in 0..2 {
                    let (stream, _) = listener.accept().unwrap();
                    handle(stream, &root, &config).unwrap();
                }
            }
        });
        assert!(
            http_request(address, "GET /health HTTP/1.1\r\nHost: local\r\n\r\n").contains("200 OK")
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let body = format!(
            r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"http-trace","spanId":"http-span","name":"turn","startTimeUnixNano":"{now}","endTimeUnixNano":"{}","attributes":[]}}]}}]}}]}}"#,
            now + 1_000_000
        );
        let response = http_request(
            address,
            &format!(
                "POST /v1/traces HTTP/1.1\r\nHost: local\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            ),
        );
        assert!(response.contains("202 Accepted"));
        assert!(response.contains("\"accepted\":1"));
        server.join().unwrap();
        assert_eq!(store::load(&root).unwrap()[0].id, "http-trace");
        let _ = std::fs::remove_dir_all(root);
    }

    fn http_request(address: std::net::SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }
}
