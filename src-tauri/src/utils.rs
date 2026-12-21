use crate::ProgressPayload;

use futures_util::StreamExt;
use lazy_static::lazy_static;
use log::warn;
use reqwest::header::{HeaderMap, HeaderValue, RANGE, USER_AGENT};
use reqwest::{self, Client};
use sevenz_rust::Password;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

lazy_static! {
    pub static ref REQWEST_CLIENT: reqwest::Client = {
        let mut headers = HeaderMap::new();

        // Add user-agent
        headers.insert(USER_AGENT, HeaderValue::from_str("YARC-Launcher (contact@yarg.in)").unwrap());

        Client::builder()
            .tcp_keepalive(Some(Duration::from_secs(10)))
            .default_headers(headers)
            .build()
            .expect("Failed to create Reqwest client.")
    };
}

const LETTERS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const EMIT_BUFFER_RATE: f64 = 1.0 / 15.0;

pub fn path_to_string(p: PathBuf) -> Result<String, String> {
    p.into_os_string()
        .into_string()
        .map_err(|e| format!("Failed to convert path to string!\n{:?}", e))
}

pub fn clear_folder(path: &Path) -> Result<(), String> {
    std::fs::remove_dir_all(path).ok();
    std::fs::create_dir_all(path).map_err(|e| {
        format!(
            "Failed to re-create folder `{}`.\n{:?}",
            path.to_string_lossy(),
            e
        )
    })?;

    Ok(())
}

fn reset_download_file(
    file: &mut BufWriter<File>,
    current_downloaded: &mut u64,
) -> Result<(), String> {
    file.flush()
        .map_err(|e| format!("Error while writing to file.\n{:?}", e))?;
    let inner = file.get_mut();
    inner
        .set_len(0)
        .and_then(|_| inner.seek(SeekFrom::Start(0)))
        .map_err(|e| format!("Error while restarting download.\n{:?}", e))?;
    // last_resume_point is deliberately left alone: the next attempt must get
    // past it to count as progress, otherwise a server that always stops at
    // the same byte would be retried forever.
    *current_downloaded = 0;
    Ok(())
}

/// Reads a "Content-Range: bytes <start>-<end>/<total>" header from a 206
/// response, returning the range start and the full file size the server sent.
fn partial_content_range(headers: &reqwest::header::HeaderMap) -> (Option<u64>, Option<u64>) {
    let Some(value) = headers
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim())
    else {
        return (None, None);
    };

    let start = value
        .strip_prefix("bytes ")
        .and_then(|v| v.split('-').next())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let total = value
        .rsplit('/')
        .next()
        .and_then(|v| v.trim().parse::<u64>().ok());

    (start, total)
}

pub async fn download(
    app_handle: Option<&AppHandle>,
    url: &str,
    output_path: &Path,
    file_count: u64,
    file_index: u64,
) -> Result<(), String> {
    let mut file = BufWriter::new(File::create(output_path).map_err(|e| {
        format!(
            "Failed to create file `{}`.\n{:?}",
            &output_path.display(),
            e
        )
    })?);
    let mut current_downloaded: u64 = 0;
    let mut last_resume_point = 0;
    // Full size of the file, when the server reported one (absent for chunked responses)
    let mut expected_total: Option<u64> = None;

    'retry: loop {
        let mut request = REQWEST_CLIENT.get(url);
        if current_downloaded > 0 {
            request = request.header(RANGE, format!("bytes={current_downloaded}-"));
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("Failed to initialize download from `{}`.\n{:?}", &url, e))?
            .error_for_status()
            .map_err(|e| {
                format!(
                    "Failed to download from `{}`. The server returned an error.\n{:?}",
                    &url, e
                )
            })?;

        if current_downloaded > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            // The server ignored our Range request and is sending the full
            // body again, so restart the file instead of appending to it.
            reset_download_file(&mut file, &mut current_downloaded)?;
        }

        if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            let (range_start, range_total) = partial_content_range(response.headers());

            if current_downloaded > 0 && range_start != Some(current_downloaded) {
                // The body doesn't provably continue where our partial file
                // ends (absent/unparseable Content-Range counts as unproven),
                // so appending it could corrupt the file. Restart instead.
                reset_download_file(&mut file, &mut current_downloaded)?;
                continue 'retry;
            }

            expected_total = range_total
                .or_else(|| response.content_length().map(|len| len + current_downloaded))
                .or(expected_total);
        } else if let Some(len) = response.content_length() {
            expected_total = Some(len);
        }
        // The progress payload reports 0 when no size is known (chunked responses)
        let reported_total = expected_total.unwrap_or(0);

        let mut stream = response.bytes_stream();

        let mut emit_timer = Instant::now();

        while let Some(item) = stream.next().await {
            let chunk = match item {
                Ok(chunk) => chunk,
                Err(e) => {
                    if expected_total == Some(current_downloaded) {
                        // We already have every byte, a late stream error doesn't matter
                        break;
                    }
                    // As long as it's making progress we'll keep trying
                    let made_progress_since_resume = current_downloaded > last_resume_point;
                    if made_progress_since_resume {
                        warn!("Error while downloading file.({e:?}) downloading file, retrying from {current_downloaded}");
                        last_resume_point = current_downloaded;
                        continue 'retry;
                    } else {
                        return Err(format!("Error while downloading file.\n{:?}", e));
                    }
                }
            };
            file.write_all(&chunk)
                .map_err(|e| format!("Error while writing to file.\n{:?}", e))?;

            current_downloaded += chunk.len() as u64;
            if let Some(total) = expected_total {
                current_downloaded = current_downloaded.min(total);
            }

            // Emitting too often could cause crashes, so buffer it to the buffer rate
            if let Some(app) = app_handle {
                if emit_timer.elapsed() >= Duration::from_secs_f64(EMIT_BUFFER_RATE) {
                    let _ = app.emit(
                        "progress_info",
                        ProgressPayload {
                            state: "downloading".to_string(),
                            current: current_downloaded + (reported_total * file_index),
                            total: reported_total * file_count,
                        },
                    );

                    emit_timer = Instant::now();
                }
            }
        }

        // A stream that ended early with bytes still missing is not a success
        if let Some(total) = expected_total {
            if current_downloaded < total {
                let made_progress_since_resume = current_downloaded > last_resume_point;
                if made_progress_since_resume {
                    warn!("Download ended early at {current_downloaded} of {total} bytes, retrying from {current_downloaded}");
                    last_resume_point = current_downloaded;
                    continue 'retry;
                }
                return Err(format!(
                    "Download from `{}` ended early ({current_downloaded} of {total} bytes downloaded).",
                    &url
                ));
            }
        }

        break;
    }

    file.flush()
        .map_err(|e| format!("Error while writing to file.\n{:?}", e))?;

    Ok(())
}

pub fn extract(from: &Path, to: &Path) -> Result<(), String> {
    let file = File::open(from).map_err(|e| format!("Error while opening file.\n{:?}", e))?;
    zip_extract::extract(file, to, false)
        .map_err(|e| format!("Error while extracting zip.\n{:?}", e))?;

    Ok(())
}

pub fn extract_7z(from: &Path, to: &Path) -> Result<(), String> {
    sevenz_rust::decompress_file(from, to)
        .map_err(|e| format!("Error while extracting 7z.\n{:?}", e))?;
    
    Ok(())
}

pub fn extract_encrypted(from: &Path, to: &Path) -> Result<(), String> {
    // Idiot prevention
    let mut chars = Vec::new();
    for i in 0i32..64 {
        let a = 5u8.wrapping_add(i.wrapping_mul(104729) as u8);
        let b = 9u8.wrapping_add(i.wrapping_mul(224737) as u8);
        let c = a.wrapping_rem(b).wrapping_rem(52);
        chars.push(
            LETTERS
                .as_bytes()
                .get(c as usize)
                .copied()
                .ok_or("Failed to index LETTERS.")? as u16,
        );
    }

    let p: &[u16] = &chars;
    sevenz_rust::decompress_file_with_password(from, to, Password::from(p)).map_err(|e| {
        format!(
            "Failed to extract setlist part `{}`.\n{:?}",
            from.display(),
            e
        )
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn start_server<F>(handler: F) -> (String, Arc<Mutex<Vec<String>>>)
    where
        F: Fn(usize, &str) -> Vec<u8> + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for idx in 0..32 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
                        }
                        Err(_) => break,
                    }
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                recorded.lock().unwrap().push(req.clone());
                let _ = stream.write_all(&handler(idx, &req));
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        (format!("http://127.0.0.1:{port}/file.bin"), requests)
    }

    fn temp_out(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("yarc-bughunt-{}-{}.bin", std::process::id(), name))
    }

    fn range_start(req: &str) -> Option<u64> {
        for line in req.lines() {
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                let v = v.trim().trim_end_matches('-').trim();
                return v.parse().ok();
            }
        }
        None
    }

    fn run_download(url: &str, out: &Path) -> Result<(), String> {
        tauri::async_runtime::block_on(async move { download(None, url, out, 1, 0).await })
    }

    #[test]
    fn chunked_download_succeeds() {
        let body: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let expected = body.clone();
        let (url, _) = start_server(move |_, _| {
            let mut resp = Vec::new();
            resp.extend_from_slice(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
            for part in body.chunks(400) {
                resp.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
                resp.extend_from_slice(part);
                resp.extend_from_slice(b"\r\n");
            }
            resp.extend_from_slice(b"0\r\n\r\n");
            resp
        });
        let out = temp_out("chunked");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("chunked download should succeed");
        let got = std::fs::read(&out).unwrap();
        assert_eq!(got, expected);
    }

    #[test]
    fn http_404_is_error() {
        let (url, requests) = start_server(|_, _| {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found".to_vec()
        });
        let out = temp_out("404");
        let _ = std::fs::remove_file(&out);
        let result = run_download(&url, &out);
        assert!(result.is_err(), "404 must be an error, got Ok with file {:?}", std::fs::read(&out).ok());
        assert_eq!(requests.lock().unwrap().len(), 1, "exactly one request expected");
    }

    #[test]
    fn normal_download_single_request() {
        let body: Vec<u8> = (0..500u32).map(|i| (i % 241) as u8).collect();
        let expected = body.clone();
        let (url, requests) = start_server(move |_, _| {
            let mut resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
            resp.extend_from_slice(&body);
            resp
        });
        let out = temp_out("normal");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("normal download should succeed");
        assert_eq!(std::fs::read(&out).unwrap(), expected);
        assert_eq!(requests.lock().unwrap().len(), 1, "exactly one request expected");
    }

    #[test]
    fn resume_when_server_honours_range() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        let expected = body.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let (url, _) = start_server(move |_, req| {
            let start = range_start(req);
            if !dropped.load(Ordering::SeqCst) && (start.is_none() || start == Some(0)) {
                dropped.store(true, Ordering::SeqCst);
                let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body[..40]);
                return resp;
            }
            match start {
                Some(s) if s > 0 => {
                    let mut resp = format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", 100 - s).into_bytes();
                    resp.extend_from_slice(&body[s as usize..]);
                    resp
                }
                _ => {
                    let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                    resp.extend_from_slice(&body);
                    resp
                }
            }
        });
        let out = temp_out("range206");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("resumed download should succeed");
        assert_eq!(std::fs::read(&out).unwrap(), expected);
    }

    #[test]
    fn resume_when_range_start_mismatches() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        let expected = body.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let mismatched = Arc::new(AtomicBool::new(false));
        let (url, _) = start_server(move |_, req| {
            let start = range_start(req);
            if !dropped.load(Ordering::SeqCst) && (start.is_none() || start == Some(0)) {
                dropped.store(true, Ordering::SeqCst);
                let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body[..40]);
                return resp;
            }
            if start == Some(40) && !mismatched.load(Ordering::SeqCst) {
                mismatched.store(true, Ordering::SeqCst);
                // 206, but starting at byte 10 instead of the requested 40
                let mut resp = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 90\r\nContent-Range: bytes 10-99/100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body[10..]);
                return resp;
            }
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&body);
            resp
        });
        let out = temp_out("rangemismatch");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("download should restart and succeed");
        assert_eq!(std::fs::read(&out).unwrap(), expected);
    }

    #[test]
    fn resume_when_server_ignores_range() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        let expected = body.clone();
        let partials = Arc::new(AtomicUsize::new(0));
        let (url, _) = start_server(move |_, req| {
            let start = range_start(req);
            if start == Some(0) || (start.is_none() && partials.load(Ordering::SeqCst) == 0) {
                partials.fetch_add(1, Ordering::SeqCst);
                let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body[..40]);
                return resp;
            }
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&body);
            resp
        });
        let out = temp_out("rangeignored");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("download should succeed by restarting when Range is ignored");
        assert_eq!(std::fs::read(&out).unwrap(), expected);
    }

    #[test]
    fn short_download_from_range_ignoring_server_errors_instead_of_looping() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        // Always promises 100 bytes, sends 40, and ignores Range.
        let (url, requests) = start_server(move |_, _| {
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&body[..40]);
            resp
        });
        let out = temp_out("truncignoring");
        let _ = std::fs::remove_file(&out);
        let result = run_download(&url, &out);
        assert!(result.is_err(), "repeatedly truncated download must error, got Ok");
        assert!(
            requests.lock().unwrap().len() < 5,
            "download must give up after a restart reaches no further than the last attempt"
        );
    }

    #[test]
    fn partial_content_without_content_range_restarts_instead_of_appending() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        let expected = body.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let (url, _) = start_server(move |_, req| {
            let start = range_start(req);
            if !dropped.load(Ordering::SeqCst) && start.is_none() {
                dropped.store(true, Ordering::SeqCst);
                let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body[..40]);
                return resp;
            }
            if start == Some(40) {
                // 206 with the whole body again, but no Content-Range.
                let mut resp = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body);
                return resp;
            }
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&body);
            resp
        });
        let out = temp_out("206nocr");
        let _ = std::fs::remove_file(&out);
        run_download(&url, &out).expect("download should restart and succeed when a 206 has no Content-Range");
        assert_eq!(std::fs::read(&out).unwrap(), expected);
    }

    #[test]
    fn persistent_partial_without_content_range_errors_instead_of_looping() {
        let body: Vec<u8> = (0..100u32).map(|i| i as u8).collect();
        // Every resume is answered 206 without Content-Range, every fresh
        // request truncates at the same byte.
        let (url, requests) = start_server(move |_, req| {
            if range_start(req).is_some_and(|s| s > 0) {
                let mut resp = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
                resp.extend_from_slice(&body);
                return resp;
            }
            let mut resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n".to_vec();
            resp.extend_from_slice(&body[..40]);
            resp
        });
        let out = temp_out("206nocrpersist");
        let _ = std::fs::remove_file(&out);
        let result = run_download(&url, &out);
        assert!(result.is_err(), "unprovable resume that never progresses must error, got Ok");
        assert!(requests.lock().unwrap().len() < 5, "download must give up instead of looping");
    }
}
