use crate::core::cache::RollingCache;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// Spawns a lightweight local HTTP/1.1 streaming server on `127.0.0.1:<port>`
/// using a pre-bound `std::net::TcpListener`.
///
/// Used on Android so HTML5 `<audio>` receives a true progressive HTTP stream
/// (starts playing after the initial 256 KB buffer, continues streaming as 1 MB
/// chunks arrive in the Rolling Cache, and supports full HTTP 206 seeking).
pub fn spawn_from_std(std_listener: std::net::TcpListener, cache: Arc<RollingCache>) {
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::from_std(std_listener) else {
            return;
        };

        loop {
            let Ok((socket, _addr)) = listener.accept().await else {
                continue;
            };
            let cache_ref = Arc::clone(&cache);
            tokio::spawn(async move {
                let _ = handle_connection(socket, cache_ref).await;
            });
        }
    });
}

async fn handle_connection(socket: TcpStream, cache: Arc<RollingCache>) -> std::io::Result<()> {
    let mut reader = BufReader::new(socket);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");

    let mut range_header: Option<String> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range_header = Some(v.trim().to_string());
            }
        }
    }

    let mut socket = reader.into_inner();

    if method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Range\r\nAccess-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length\r\nConnection: close\r\n\r\n";
        socket.write_all(resp.as_bytes()).await?;
        let _ = socket.shutdown().await;
        return Ok(());
    }

    if method != "GET" && method != "HEAD" {
        socket
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n")
            .await?;
        let _ = socket.shutdown().await;
        return Ok(());
    }

    let path_only = raw_target.split('?').next().unwrap_or("");
    let raw_key = path_only.strip_prefix("/track/").unwrap_or("");

    let Some((total, mime_type)) = cache.get_stream_meta(raw_key) else {
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n")
            .await?;
        let _ = socket.shutdown().await;
        return Ok(());
    };

    if total == 0 {
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n")
            .await?;
        let _ = socket.shutdown().await;
        return Ok(());
    }

    let (start, end, is_partial) = match range_header
        .as_deref()
        .and_then(|h| parse_http_range(h, total))
    {
        Some((s, e)) => (s, e, true),
        None => (0, total - 1, false),
    };

    let content_len = end - start + 1;
    let headers = if is_partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\n\
             Content-Type: {mime_type}\r\n\
             Accept-Ranges: bytes\r\n\
             Content-Range: bytes {start}-{end}/{total}\r\n\
             Content-Length: {content_len}\r\n\
             Cache-Control: no-store\r\n\
             Access-Control-Allow-Origin: *\r\n\
             Access-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length\r\n\
             Connection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: {mime_type}\r\n\
             Accept-Ranges: bytes\r\n\
             Content-Length: {content_len}\r\n\
             Cache-Control: no-store\r\n\
             Access-Control-Allow-Origin: *\r\n\
             Access-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length\r\n\
             Connection: close\r\n\r\n"
        )
    };

    socket.write_all(headers.as_bytes()).await?;

    if method == "HEAD" {
        let _ = socket.shutdown().await;
        return Ok(());
    }

    let mut cursor = start;
    while cursor <= end {
        let Some(chunk) = cache.read_stream_chunk(raw_key, cursor, end).await else {
            break;
        };
        if chunk.is_empty() {
            break;
        }
        if socket.write_all(&chunk).await.is_err() {
            // Client closed connection (e.g. user skipped or seeked)
            break;
        }
        cursor += chunk.len() as u64;
    }

    let _ = socket.shutdown().await;
    Ok(())
}

fn parse_http_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;

    let start_s = start_str.trim();
    let end_s = end_str.trim();

    if start_s.is_empty() {
        let suffix = end_s.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }

    let start = start_s.parse::<u64>().ok()?;
    if start >= total {
        return None;
    }

    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total - 1)
    };

    if end < start {
        return None;
    }

    Some((start, end))
}
