//! A web server on 127.0.0.1 for the video and audio files viewers play.
//! WebKit's media player reads only http(s), blob: and file: URLs, and it
//! reads file: URLs inside WebKit's sandbox, which can't see your files. The
//! server serves only the files viewers have asked it for, each at an
//! address no one can guess, and answers the range requests seeking makes.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gtk::glib;
use insulr_core::fds;

/// The longest request head the server reads.
const HEAD_LIMIT: u64 = 16 << 10;
/// How long a connection gets to send its request.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How many connections can have a request still to send. Every user of this
/// computer can make one, and each takes a thread.
const MOST_WAITING: usize = 64;

struct Server {
    port: u16,
    files: Mutex<Files>,
}

#[derive(Default)]
struct Files {
    /// Each file's address, so it keeps one.
    ids: HashMap<PathBuf, String>,
    /// The file at each address, and its type.
    served: HashMap<String, (PathBuf, String)>,
}

static SERVER: OnceLock<Result<Arc<Server>, String>> = OnceLock::new();

/// The address WebKit's media player can read `path`, of type `mime`, from.
pub fn url(path: &Path, mime: &str) -> Result<String, String> {
    let server = SERVER.get_or_init(start).as_ref().map_err(Clone::clone)?;
    let mut files = server.files.lock().unwrap_or_else(|e| e.into_inner());
    let id = match files.ids.get(path) {
        Some(id) => id.clone(),
        None => {
            let id = token().map_err(|e| e.to_string())?;
            files.ids.insert(path.to_owned(), id.clone());
            id
        }
    };
    files.served.insert(id.clone(), (path.to_owned(), mime.to_owned()));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(format!("http://127.0.0.1:{}/{id}/{}", server.port, glib::Uri::escape_string(&name, None, false)))
}

fn start() -> Result<Arc<Server>, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let server = Arc::new(Server { port, files: Mutex::default() });
    let shared = server.clone();
    std::thread::Builder::new()
        .name("viewer-server".into())
        .spawn(move || {
            // Cloned for each connection whose request is waited for.
            let waiting = Arc::new(());
            for stream in fds::connections(listener.incoming()) {
                if Arc::strong_count(&waiting) > MOST_WAITING {
                    continue;
                }
                let (server, waits) = (shared.clone(), waiting.clone());
                let _ = std::thread::Builder::new().name("viewer-request".into()).spawn(move || {
                    // A player that seeks closes the connection it was
                    // reading from, so failures here are expected.
                    let _ = server.answer(&stream, waits);
                });
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(server)
}

/// 128 random bits, in hex.
fn token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Server {
    /// Answers one request, then closes the connection. `waits` goes once
    /// it has asked for a file by its address, which others don't know.
    fn answer(&self, mut stream: &TcpStream, waits: Arc<()>) -> io::Result<()> {
        stream.set_read_timeout(Some(TIMEOUT))?;
        let mut head = BufReader::new(stream).take(HEAD_LIMIT);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if head.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                break;
            }
            lines.push(line.to_owned());
        }
        let mut request = lines.first().map(|l| l.split(' ')).into_iter().flatten();
        let (method, target) = (request.next(), request.next().unwrap_or_default());
        if method != Some("GET") && method != Some("HEAD") {
            return respond(stream, "405 Method Not Allowed", &[]);
        }
        let id = target.strip_prefix('/').and_then(|t| t.split(['/', '?']).next()).unwrap_or_default();
        let found = self.files.lock().unwrap_or_else(|e| e.into_inner()).served.get(id).cloned();
        let Some((path, mime)) = found else { return respond(stream, "404 Not Found", &[]) };
        drop(waits);
        let Ok(mut file) = File::open(&path) else { return respond(stream, "404 Not Found", &[]) };
        let size = file.metadata()?.len();
        let header = lines.iter().skip(1).find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.trim().eq_ignore_ascii_case("range").then(|| value.trim())
        });
        let (part, start, end) = match range(header, size) {
            Range::Whole => (false, 0, size),
            Range::Part(start, end) => (true, start, end),
            Range::Unsatisfiable => {
                return respond(stream, "416 Range Not Satisfiable", &[("Content-Range", format!("bytes */{size}"))]);
            }
        };
        let mut headers = vec![
            ("Content-Type", mime),
            ("Content-Length", (end - start).to_string()),
            ("Accept-Ranges", "bytes".into()),
            ("Cache-Control", "no-store".into()),
        ];
        if part {
            headers.push(("Content-Range", format!("bytes {start}-{}/{size}", end - 1)));
        }
        respond(stream, if part { "206 Partial Content" } else { "200 OK" }, &headers)?;
        if method == Some("GET") {
            file.seek(SeekFrom::Start(start))?;
            io::copy(&mut file.take(end - start), &mut stream)?;
        }
        Ok(())
    }
}

fn respond(mut stream: &TcpStream, status: &str, headers: &[(&str, String)]) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !headers.iter().any(|(name, _)| *name == "Content-Length") {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())
}

/// What a `Range` header asks for.
#[derive(Debug, PartialEq, Eq)]
enum Range {
    /// The whole file: there's no header, or it isn't one range of bytes.
    Whole,
    /// From a byte up to, but not including, another.
    Part(u64, u64),
    /// Bytes past the end.
    Unsatisfiable,
}

fn range(header: Option<&str>, size: u64) -> Range {
    let Some((first, last)) = header.and_then(|h| h.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) else {
        return Range::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    let bounds = if first.is_empty() {
        last.parse::<u64>().ok().map(|suffix| (size.saturating_sub(suffix), size))
    } else {
        let start = first.parse::<u64>().ok();
        let end = if last.is_empty() { Some(u64::MAX) } else { last.parse::<u64>().ok().map(|l| l.saturating_add(1)) };
        start.zip(end).filter(|(start, end)| start < end)
    };
    match bounds.map(|(start, end)| (start, end.min(size))) {
        None => Range::Whole,
        Some((start, end)) if start < end => Range::Part(start, end),
        Some(_) => Range::Unsatisfiable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(range(None, 100), Range::Whole);
        assert_eq!(range(Some("bytes=0-"), 100), Range::Part(0, 100));
        assert_eq!(range(Some("bytes=10-19"), 100), Range::Part(10, 20));
        assert_eq!(range(Some("bytes=90-200"), 100), Range::Part(90, 100));
        assert_eq!(range(Some("bytes=-30"), 100), Range::Part(70, 100));
        assert_eq!(range(Some("bytes=-300"), 100), Range::Part(0, 100));
        assert_eq!(range(Some("bytes=100-"), 100), Range::Unsatisfiable);
        assert_eq!(range(Some("bytes=-0"), 100), Range::Unsatisfiable);
        // Several ranges, or nonsense, get the whole file.
        assert_eq!(range(Some("bytes=0-1,5-6"), 100), Range::Whole);
        assert_eq!(range(Some("bytes=5-1"), 100), Range::Whole);
        assert_eq!(range(Some("items=0-1"), 100), Range::Whole);
    }

    fn get(url: &str, range: Option<&str>) -> String {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, target) = rest.split_at(rest.find('/').unwrap());
        let mut stream = TcpStream::connect(host).unwrap();
        let range = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: {host}\r\n{range}\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn waits_for_so_many_requests_at_once() {
        let server = start().unwrap();
        let connect = || TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        let turned_away = |mut stream: TcpStream| {
            stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            stream.read(&mut [0]).is_ok()
        };
        let waiting: Vec<TcpStream> = (0..MOST_WAITING).map(|_| connect()).collect();
        assert!(turned_away(connect()));
        drop(waiting);
        // those that went make room
        assert!((0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !turned_away(connect())
        }));
        let reply = get(&format!("http://127.0.0.1:{}/0123456789abcdef0123456789abcdef/x", server.port), None);
        assert!(reply.starts_with("HTTP/1.1 404 "), "{reply}");
    }

    #[test]
    fn serves_only_files_asked_for() {
        let dir = std::env::temp_dir().join(format!("insulr-viewer-server-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip one.webm");
        std::fs::write(&path, "0123456789").unwrap();
        let url = super::url(&path, "video/webm").unwrap();
        assert!(url.ends_with("/clip%20one.webm"), "{url}");
        assert_eq!(super::url(&path, "video/webm").unwrap(), url);

        let whole = get(&url, None);
        assert!(whole.starts_with("HTTP/1.1 200 OK\r\n"), "{whole}");
        assert!(whole.contains("Content-Type: video/webm\r\n"), "{whole}");
        assert!(whole.ends_with("\r\n\r\n0123456789"), "{whole}");

        let part = get(&url, Some("bytes=2-4"));
        assert!(part.starts_with("HTTP/1.1 206 Partial Content\r\n"), "{part}");
        assert!(part.contains("Content-Range: bytes 2-4/10\r\n"), "{part}");
        assert!(part.ends_with("\r\n\r\n234"), "{part}");

        let past = get(&url, Some("bytes=10-"));
        assert!(past.starts_with("HTTP/1.1 416 "), "{past}");

        let (base, _) = url.rsplit_once('/').unwrap();
        let (origin, _) = base.rsplit_once('/').unwrap();
        assert!(get(&format!("{origin}/0123456789abcdef0123456789abcdef/x"), None).starts_with("HTTP/1.1 404 "));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
