use crate::ingest;
use crate::model::Config;
use crate::store;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;

pub fn serve(address: &str, store_path: &Path) -> Result<(), String> {
    serve_with_config(address, store_path, &Config::default())
}

pub fn serve_with_config(address: &str, store_path: &Path, config: &Config) -> Result<(), String> {
    let listener = TcpListener::bind(address).map_err(|error| error.to_string())?;
    println!("listening on http://{address} POST /v1/traces");
    for incoming in listener.incoming() {
        let stream = incoming.map_err(|error| error.to_string())?;
        if let Err(error) = handle(stream, store_path, config) {
            eprintln!("collector request failed: {error}");
        }
    }
    Ok(())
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
            if request.len() >= header_end + 4 + length {
                break;
            }
        }
    }
    let header_end = find_header_end(&request).ok_or("incomplete HTTP request")?;
    let headers = &request[..header_end];
    let body = &request[header_end + 4..];
    let first_line = std::str::from_utf8(headers)
        .map_err(|error| error.to_string())?
        .lines()
        .next()
        .unwrap_or_default();
    if !first_line.starts_with("POST /v1/traces ") {
        return respond(&mut stream, 404, json!({"error":"not found"}));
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
    } else if status == 400 {
        "Bad Request"
    } else {
        "Not Found"
    };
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
