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
    if let Err(e) = std::fs::remove_dir_all(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!(
                "Failed to clear folder `{}`.\n{:?}",
                path.to_string_lossy(),
                e
            ));
        }
    }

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
    // Don't reset last_retry_position, or a server that always stops at the
    // same byte would look like progress on every try and never give up.
    *current_downloaded = 0;
    Ok(())
}

/// The parts of a "Content-Range: bytes <start>-<end>/<total>" header on a 206
/// response: where the sent bytes start and the full size of the file.
struct ContentRange {
    start: Option<u64>,
    total: Option<u64>,
}

impl ContentRange {
    fn from_headers(headers: &HeaderMap) -> Self {
        let Some(value) = headers
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim())
        else {
            return ContentRange { start: None, total: None };
        };

        let start = value
            .strip_prefix("bytes ")
            .and_then(|v| v.split('-').next())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let total = value
            .rsplit('/')
            .next()
            .and_then(|v| v.trim().parse::<u64>().ok());

        ContentRange { start, total }
    }
}

fn is_partial_content(response: &reqwest::Response) -> bool {
    response.status() == reqwest::StatusCode::PARTIAL_CONTENT
}

fn expected_file_size(
    response: &reqwest::Response,
    already_downloaded: u64,
    previous_estimate: Option<u64>,
) -> Option<u64> {
    let body_length = response.content_length();

    if is_partial_content(response) {
        ContentRange::from_headers(response.headers())
            .total
            .or_else(|| body_length.map(|len| len + already_downloaded))
            .or(previous_estimate)
    } else {
        body_length.or(previous_estimate)
    }
}

async fn request_from(url: &str, already_downloaded: u64) -> Result<reqwest::Response, String> {
    let mut request = REQWEST_CLIENT.get(url);
    if already_downloaded > 0 {
        request = request.header(RANGE, format!("bytes={already_downloaded}-"));
    }

    request
        .send()
        .await
        .map_err(|e| format!("Failed to initialize download from `{}`.\n{:?}", &url, e))?
        .error_for_status()
        .map_err(|e| {
            format!(
                "Failed to download from `{}`. The server returned an error.\n{:?}",
                &url, e
            )
        })
}

struct ProgressReporter<'a> {
    app_handle: Option<&'a AppHandle>,
    file_count: u64,
    file_index: u64,
}

impl ProgressReporter<'_> {
    fn report(&self, downloaded: u64, file_size: Option<u64>) {
        let Some(app) = self.app_handle else {
            return;
        };

        // The progress payload reports 0 when no size is known (chunked responses)
        let file_size = file_size.unwrap_or(0);
        let _ = app.emit(
            "progress_info",
            ProgressPayload {
                state: "downloading".to_string(),
                current: downloaded + (file_size * self.file_index),
                total: file_size * self.file_count,
            },
        );
    }
}

struct StreamEnd {
    downloaded: u64,
    error: Option<reqwest::Error>,
}

enum Interruption {
    StreamError(reqwest::Error),
    EndedEarly { file_size: u64 },
}

impl Interruption {
    fn of(stream_end: StreamEnd, file_size: Option<u64>) -> Option<Self> {
        match (stream_end.error, file_size) {
            (_, Some(size)) if stream_end.downloaded >= size => None,
            (Some(e), _) => Some(Interruption::StreamError(e)),
            (None, Some(size)) => Some(Interruption::EndedEarly { file_size: size }),
            (None, None) => None,
        }
    }

    fn retry_warning(&self, downloaded: u64) -> String {
        match self {
            Interruption::StreamError(e) => format!("Error while downloading file.({e:?}) downloading file, retrying from {downloaded}"),
            Interruption::EndedEarly { file_size } => format!("Download ended early at {downloaded} of {file_size} bytes, retrying from {downloaded}"),
        }
    }

    fn into_error(self, url: &str, downloaded: u64) -> String {
        match self {
            Interruption::StreamError(e) => format!("Error while downloading file.\n{:?}", e),
            Interruption::EndedEarly { file_size } => format!("Download from `{}` ended early ({downloaded} of {file_size} bytes downloaded).", url),
        }
    }
}

async fn write_body_to_file(
    response: reqwest::Response,
    file: &mut BufWriter<File>,
    already_downloaded: u64,
    file_size: Option<u64>,
    progress: &ProgressReporter<'_>,
) -> Result<StreamEnd, String> {
    let mut downloaded = already_downloaded;
    let mut stream = response.bytes_stream();
    let mut emit_timer = Instant::now();

    while let Some(item) = stream.next().await {
        let chunk = match item {
            Ok(chunk) => chunk,
            Err(e) => return Ok(StreamEnd { downloaded, error: Some(e) }),
        };
        file.write_all(&chunk)
            .map_err(|e| format!("Error while writing to file.\n{:?}", e))?;

        downloaded += chunk.len() as u64;
        if let Some(size) = file_size {
            downloaded = downloaded.min(size);
        }

        // Emitting too often could cause crashes, so buffer it to the buffer rate
        if emit_timer.elapsed() >= Duration::from_secs_f64(EMIT_BUFFER_RATE) {
            progress.report(downloaded, file_size);
            emit_timer = Instant::now();
        }
    }

    Ok(StreamEnd { downloaded, error: None })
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
    let progress = ProgressReporter { app_handle, file_count, file_index };

    let mut current_downloaded: u64 = 0;
    let mut last_retry_position: u64 = 0;
    // Full size of the file, when the server reported one (absent for chunked responses)
    let mut file_size: Option<u64> = None;

    loop {
        let response = request_from(url, current_downloaded).await?;

        if current_downloaded > 0 {
            let resumed = is_partial_content(&response);
            let continues_partial_file = resumed
                && ContentRange::from_headers(response.headers()).start == Some(current_downloaded);

            if !continues_partial_file {
                // The body doesn't provably pick up where our partial file ends,
                // so start the file over instead of appending to it. A full body
                // can still be used; a partial one has to be requested again.
                reset_download_file(&mut file, &mut current_downloaded)?;
                if resumed {
                    continue;
                }
            }
        }

        file_size = expected_file_size(&response, current_downloaded, file_size);

        let stream_end = write_body_to_file(response, &mut file, current_downloaded, file_size, &progress).await?;
        current_downloaded = stream_end.downloaded;

        let Some(interruption) = Interruption::of(stream_end, file_size) else {
            break;
        };

        let made_progress_since_last_retry = current_downloaded > last_retry_position;
        if !made_progress_since_last_retry {
            return Err(interruption.into_error(url, current_downloaded));
        }

        warn!("{}", interruption.retry_warning(current_downloaded));
        last_retry_position = current_downloaded;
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
