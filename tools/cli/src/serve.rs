use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};
use serde_json::json;

use crate::args::Args;
use crate::compression::{self, Encoding};
use crate::project::{Platform, Project};
use crate::{Result, build};

const RELOAD: &str = "let revision=Number(new URL(import.meta.url).searchParams.get('revision'));let overlay;setInterval(async()=>{try{const r=await fetch('/__glory_dev/state',{cache:'no-store'});const s=await r.json();if(s.error){if(!overlay){overlay=document.createElement('pre');overlay.setAttribute('role','alert');document.body.prepend(overlay);}overlay.textContent=s.error;}else{overlay?.remove();overlay=null;}if(revision!==s.revision){location.reload();}revision=s.revision;}catch{}},750);";

const MAX_CONNECTIONS: usize = 8;
const IO_TICK: Duration = Duration::from_millis(25);
#[derive(Clone, Copy)]
struct Deadlines {
    headers: Duration,
    response: Duration,
}
impl Default for Deadlines {
    fn default() -> Self {
        Self {
            headers: Duration::from_secs(2),
            response: Duration::from_secs(10),
        }
    }
}

/// Only admitted connections own threads. Excess sockets are closed without
/// queuing work; the watch/build loop never waits for a client's socket IO.
struct Connections {
    workers: Vec<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    deadlines: Deadlines,
}
impl Connections {
    fn new(stop: Arc<AtomicBool>, deadlines: Deadlines) -> Self {
        Self {
            workers: Vec::new(),
            stop,
            deadlines,
        }
    }
    fn accept(
        &mut self,
        listener: &TcpListener,
        root: &Path,
        revision: u64,
        error: Option<&str>,
        reload: bool,
    ) -> Result<()> {
        let mut index = 0;
        while index < self.workers.len() {
            if self.workers[index].is_finished() {
                let _ = self.workers.swap_remove(index).join();
            } else {
                index += 1;
            }
        }
        for _ in 0..32 {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    if self.workers.len() == MAX_CONNECTIONS {
                        continue;
                    }
                    let root = root.to_path_buf();
                    let error = error.map(str::to_owned);
                    let stop = self.stop.clone();
                    let deadlines = self.deadlines;
                    self.workers.push(
                        std::thread::Builder::new()
                            .name("glory-dev-http".into())
                            .spawn(move || {
                                if let Err(error) = respond(
                                    &mut stream,
                                    &root,
                                    revision,
                                    error.as_deref(),
                                    reload,
                                    deadlines,
                                    &stop,
                                ) && !stop.load(Ordering::Acquire)
                                {
                                    eprintln!("HTTP: {error}");
                                }
                            })
                            .map_err(|error| error.to_string())?,
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }
}
impl Drop for Connections {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Socket timeouts are short cancellation checkpoints. The phase deadline is
/// absolute, so receiving or sending another byte never renews it.
struct Connection<'a> {
    socket: &'a mut TcpStream,
    stop: &'a AtomicBool,
    deadline: Instant,
}
impl Connection<'_> {
    fn perform<T>(
        &mut self,
        writing: bool,
        mut operation: impl FnMut(&mut TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(io::Error::other("HTTP request cancelled"));
            }
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .filter(|time| !time.is_zero())
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "HTTP phase deadline"))?;
            if writing {
                self.socket
                    .set_write_timeout(Some(remaining.min(IO_TICK)))?;
            } else {
                self.socket.set_read_timeout(Some(remaining.min(IO_TICK)))?;
            }
            match operation(self.socket) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }
}
impl Read for Connection<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.perform(false, |socket| socket.read(buffer))
    }
}
impl Write for Connection<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.perform(true, |socket| socket.write(buffer))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.perform(true, Write::flush)
    }
}

pub fn serve(mut project: Project, mut args: Args) -> Result<()> {
    if project.platform != Platform::Web {
        return crate::native_dev::serve(project, args);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Release)).map_err(|e| e.to_string())?;
    args.cancel = Some(stop.clone());
    project.cancel = Some(stop.clone());
    let built = build::build(&project, &args)?;
    let directory = built.directory.ok_or("Web build has no output directory")?;
    let listener =
        TcpListener::bind(("127.0.0.1", args.port.or(project.host.port).unwrap_or(8080)))
            .map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let changed = Arc::new(AtomicBool::new(false));
    let mut watcher = if args.watch {
        Some(watch(&project, changed.clone())?)
    } else {
        None
    };
    let mut revision = 1_u64;
    let mut error = None;
    let mut last_event = None;
    println!(
        "Glory: http://{} (Ctrl+C to stop)",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    let mut connections = Connections::new(stop.clone(), Deadlines::default());
    while !stop.load(Ordering::Acquire) {
        connections.accept(
            &listener,
            &directory,
            revision,
            error.as_deref(),
            args.watch,
        )?;
        if changed.swap(false, Ordering::AcqRel) {
            last_event = Some(Instant::now());
        }
        if last_event.is_some_and(|time| time.elapsed() >= Duration::from_millis(200)) {
            last_event = None;
            println!("Sources changed; rebuilding...");
            match Project::load(&project.manifest, &args).and_then(|current| {
                build::build(&current, &args)?;
                Ok(current)
            }) {
                Ok(current) => {
                    project = current;
                    revision = revision
                        .checked_add(1)
                        .ok_or("development revision exhausted")?;
                    error = None;
                    watcher = Some(watch(&project, changed.clone())?);
                    println!("Rebuild complete (revision {revision})");
                }
                Err(message) => {
                    eprintln!("{message}");
                    error = Some(message.chars().take(32_768).collect::<String>());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(watcher);
    Ok(())
}

pub(crate) fn watch(
    project: &Project,
    changed: Arc<AtomicBool>,
) -> Result<notify::RecommendedWatcher> {
    let build_root = project.paths.root.clone();
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(event) if !matches!(event.kind, notify::EventKind::Access(_)) => {
                if event.paths.iter().any(|path| {
                    !path.starts_with(&build_root)
                        && !path.components().any(|part| {
                            matches!(
                                part.as_os_str().to_str(),
                                Some(".git" | "target" | "node_modules")
                            )
                        })
                }) {
                    changed.store(true, Ordering::Release);
                }
            }
            Err(error) => eprintln!("watch: {error}"),
            _ => {}
        })
        .map_err(|e| e.to_string())?;
    let mut roots = project.watch_roots.clone();
    roots.sort();
    roots.dedup();
    let mut installed = Vec::<PathBuf>::new();
    for root in roots {
        if installed.iter().any(|parent| root.starts_with(parent)) {
            continue;
        }
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|e| format!("watch {}: {e}", root.display()))?;
        installed.push(root);
    }
    Ok(watcher)
}

fn respond(
    stream: &mut TcpStream,
    root: &Path,
    revision: u64,
    error: Option<&str>,
    reload: bool,
    deadlines: Deadlines,
    stop: &AtomicBool,
) -> Result<()> {
    // Windows accepts can inherit the listener's nonblocking mode.
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    let mut connection = Connection {
        socket: stream,
        stop,
        deadline: Instant::now() + deadlines.headers,
    };
    let stream = &mut connection;
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let count = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if count == 0 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..count]);
        if request.len() > 16_384 {
            return reply(
                stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"header too large",
                false,
            );
        }
    }
    stream.deadline = Instant::now() + deadlines.response;
    let request = match std::str::from_utf8(&request) {
        Ok(request) => request,
        Err(_) => {
            return reply(
                stream,
                "400 Bad Request",
                "text/plain",
                b"invalid request",
                false,
            );
        }
    };
    let Some((method, url)) = local_request(
        request,
        stream.socket.local_addr().map_err(|e| e.to_string())?,
    ) else {
        return reply(
            stream,
            "400 Bad Request",
            "text/plain",
            b"invalid request authority",
            false,
        );
    };
    let head = method == "HEAD";
    if !matches!(method, "GET" | "HEAD") {
        return reply(
            stream,
            "405 Method Not Allowed",
            "text/plain",
            b"GET or HEAD required",
            false,
        );
    }
    let path = url.split('?').next().unwrap_or("");
    if path == "/__glory_dev/state" {
        let body = serde_json::to_vec(&json!({ "revision": revision, "error": error }))
            .map_err(|e| e.to_string())?;
        return reply(stream, "200 OK", "application/json", &body, head);
    }
    if path == "/__glory_dev/reload.js" {
        return reply(stream, "200 OK", "text/javascript", RELOAD.as_bytes(), head);
    }
    let relative = match decode_path(path) {
        Ok(path) => path,
        Err(_) => {
            return reply(
                stream,
                "400 Bad Request",
                "text/plain",
                b"invalid path",
                head,
            );
        }
    };
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut spa_fallback = false;
    let file = match root.join(&relative).canonicalize() {
        Ok(file) if file.starts_with(&canonical_root) && file.is_file() => file,
        _ if accepts_spa_fallback(request, &relative) => {
            match canonical_root.join("index.html").canonicalize() {
                Ok(index) if index.starts_with(&canonical_root) && index.is_file() => {
                    spa_fallback = true;
                    index
                }
                _ => return reply(stream, "404 Not Found", "text/plain", b"not found", head),
            }
        }
        _ => return reply(stream, "404 Not Found", "text/plain", b"not found", head),
    };
    let accept_encoding = request
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("accept-encoding"))
        .map(|(_, value)| value.trim())
        .collect::<Vec<_>>()
        .join(",");
    let sidecar = |encoding: Encoding| {
        if reload || spa_fallback {
            return None;
        }
        encoding
            .sidecar(&file)
            .canonicalize()
            .ok()
            .filter(|path| path.starts_with(&canonical_root) && path.is_file())
    };
    let gzip = sidecar(Encoding::Gzip);
    let brotli = sidecar(Encoding::Brotli);
    let encoding = match compression::negotiate(&accept_encoding, gzip.is_some(), brotli.is_some())
    {
        Ok(encoding) => encoding,
        Err(_) => {
            return reply(
                stream,
                "406 Not Acceptable",
                "text/plain",
                b"no acceptable content encoding",
                head,
            );
        }
    };
    let selected = match encoding {
        Encoding::Identity => &file,
        Encoding::Gzip => gzip.as_ref().expect("negotiated gzip sidecar"),
        Encoding::Brotli => brotli.as_ref().expect("negotiated Brotli sidecar"),
    };
    let kind = match file
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "wasm" => "application/wasm",
        "css" => "text/css",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    };
    if !(reload || spa_fallback) || kind != "text/html; charset=utf-8" {
        let file = std::fs::File::open(selected).map_err(|e| e.to_string())?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        send_headers(stream, "200 OK", kind, length, encoding)?;
        if !head && io::copy(&mut file.take(length), stream).map_err(|e| e.to_string())? != length {
            return Err("file truncated while serving".into());
        }
        return Ok(());
    }
    let mut body = std::fs::read(selected).map_err(|e| e.to_string())?;
    if let Ok(html) = std::str::from_utf8(&body) {
        let mut rewritten = if spa_fallback {
            inject_root_base(html)
        } else {
            html.to_owned()
        };
        if reload {
            let script = format!(
                "<script type=\"module\" src=\"/__glory_dev/reload.js?revision={revision}\"></script>"
            );
            let position = rewritten.rfind("</body>").unwrap_or(rewritten.len());
            rewritten.insert_str(position, &script);
        }
        body = rewritten.into_bytes();
    }
    reply_encoded(stream, "200 OK", kind, &body, head, encoding)
}

// Loopback binding alone does not prevent a browser using an attacker-controlled
// DNS name. Check the HTTP authority before serving files or development state.
fn local_request(request: &str, address: SocketAddr) -> Option<(&str, &str)> {
    if !address.ip().is_loopback() {
        return None;
    }
    let (headers, _) = request.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    let mut words = lines.next()?.split(' ');
    let (method, target, version) = (words.next()?, words.next()?, words.next()?);
    if method.is_empty()
        || !method
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
        || !target.starts_with('/')
        || target
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
        || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || words.next().is_some()
    {
        return None;
    }
    let mut host = None;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() && byte != b'\t')
        {
            return None;
        }
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return None;
            }
            host = Some(value.trim_matches([' ', '\t']));
        }
    }
    match host {
        Some(host) if local_authority(host, address) => Some((method, target)),
        None if version == "HTTP/1.0" => Some((method, target)),
        _ => None,
    }
}

fn local_authority(authority: &str, address: SocketAddr) -> bool {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, suffix)) = rest.split_once(']') else {
            return false;
        };
        let port = if suffix.is_empty() {
            None
        } else {
            suffix.strip_prefix(':')
        };
        if !suffix.is_empty() && port.is_none() {
            return false;
        }
        // Brackets are only valid around an IPv6 literal.
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        (host, port)
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        Some(value) if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
            match value.parse::<u16>() {
                Ok(port) => port,
                Err(_) => return false,
            }
        }
        None => 80,
        _ => return false,
    };
    port == address.port()
        && (host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip == address.ip()))
}

fn reply(stream: &mut impl Write, status: &str, kind: &str, body: &[u8], head: bool) -> Result<()> {
    reply_encoded(stream, status, kind, body, head, Encoding::Identity)
}

fn reply_encoded(
    stream: &mut impl Write,
    status: &str,
    kind: &str,
    body: &[u8],
    head: bool,
    encoding: Encoding,
) -> Result<()> {
    send_headers(stream, status, kind, body.len() as u64, encoding)?;
    if !head {
        stream.write_all(body).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn send_headers(
    stream: &mut impl Write,
    status: &str,
    kind: &str,
    length: u64,
    encoding: Encoding,
) -> Result<()> {
    let encoding = match encoding {
        Encoding::Identity => "",
        Encoding::Gzip => "Content-Encoding: gzip\r\n",
        Encoding::Brotli => "Content-Encoding: br\r\n",
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{encoding}Vary: Accept-Encoding\r\nCache-Control: no-store\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n", length).map_err(|e| e.to_string())?;
    Ok(())
}

struct HtmlInsertionScan {
    has_effective_base_href: bool,
    head_end: Option<usize>,
    html_end: Option<usize>,
    doctype_end: Option<usize>,
}

struct StartTag<'a> {
    name: &'a str,
    end: usize,
    has_effective_href: bool,
}

fn is_html_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn find_declaration_or_tag_close(bytes: &[u8], mut index: usize) -> Option<usize> {
    let mut quote = None;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(delim) if byte == delim => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => return Some(index + 1),
            None => {}
        }
        index += 1;
    }
    None
}

fn parse_start_tag(html: &str, start: usize) -> Option<StartTag<'_>> {
    let bytes = html.as_bytes();
    let name_start = start + 1;
    let mut index = name_start;
    while index < bytes.len()
        && !is_html_space(bytes[index])
        && bytes[index] != b'/'
        && bytes[index] != b'>'
    {
        index += 1;
    }
    let name = &html[name_start..index];
    let is_base = name.eq_ignore_ascii_case("base");
    let mut seen_href = false;
    let mut has_effective_href = false;

    while index < bytes.len() {
        while index < bytes.len() && (is_html_space(bytes[index]) || bytes[index] == b'/') {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        if bytes[index] == b'>' {
            return Some(StartTag {
                name,
                end: index + 1,
                has_effective_href,
            });
        }

        let attr_start = index;
        while index < bytes.len()
            && !is_html_space(bytes[index])
            && !matches!(bytes[index], b'=' | b'/' | b'>')
        {
            index += 1;
        }
        let attr_name = &html[attr_start..index];
        while index < bytes.len() && is_html_space(bytes[index]) {
            index += 1;
        }

        let attr_value = if bytes.get(index) == Some(&b'=') {
            index += 1;
            while index < bytes.len() && is_html_space(bytes[index]) {
                index += 1;
            }
            match bytes.get(index).copied() {
                Some(quote @ (b'"' | b'\'')) => {
                    index += 1;
                    let value_start = index;
                    while index < bytes.len() && bytes[index] != quote {
                        index += 1;
                    }
                    if index >= bytes.len() {
                        return None;
                    }
                    let value = &html[value_start..index];
                    index += 1;
                    value
                }
                Some(_) => {
                    let value_start = index;
                    while index < bytes.len()
                        && !is_html_space(bytes[index])
                        && bytes[index] != b'>'
                    {
                        index += 1;
                    }
                    &html[value_start..index]
                }
                None => return None,
            }
        } else {
            ""
        };

        if is_base && attr_name.eq_ignore_ascii_case("href") && !seen_href {
            seen_href = true;
            has_effective_href = !attr_value
                .trim_matches(|ch: char| ch.is_ascii_whitespace())
                .is_empty();
        }
    }
    None
}

fn is_raw_text_tag(name: &str) -> bool {
    [
        "script", "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes", "noscript",
    ]
    .iter()
    .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn skip_raw_text_element(bytes: &[u8], mut index: usize, tag_name: &str) -> usize {
    let name_len = tag_name.len();
    while index < bytes.len() {
        if bytes[index] == b'<'
            && bytes.get(index + 1) == Some(&b'/')
            && bytes
                .get(index + 2..index + 2 + name_len)
                .is_some_and(|slice| slice.eq_ignore_ascii_case(tag_name.as_bytes()))
            && bytes
                .get(index + 2 + name_len)
                .is_some_and(|&byte| is_html_space(byte) || byte == b'/' || byte == b'>')
        {
            return bytes[index + 2 + name_len..]
                .iter()
                .position(|&byte| byte == b'>')
                .map_or(bytes.len(), |close| index + 2 + name_len + close + 1);
        }
        index += 1;
    }
    bytes.len()
}

fn scan_html_for_base(html: &str) -> HtmlInsertionScan {
    let bytes = html.as_bytes();
    let mut scan = HtmlInsertionScan {
        has_effective_base_href: false,
        head_end: None,
        html_end: None,
        doctype_end: None,
    };
    let mut template_depth = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        if bytes[index..].starts_with(b"<!-->") {
            index += 5;
            continue;
        }
        if bytes[index..].starts_with(b"<!--->") {
            index += 6;
            continue;
        }
        if bytes[index..].starts_with(b"<!--") {
            index = bytes[index + 4..]
                .windows(3)
                .position(|window| window == b"-->")
                .map_or(bytes.len(), |end| index + 4 + end + 3);
            continue;
        }
        if bytes[index..].starts_with(b"<![CDATA[") {
            index = bytes[index + 9..]
                .windows(3)
                .position(|window| window == b"]]>")
                .map_or(bytes.len(), |end| index + 9 + end + 3);
            continue;
        }
        if bytes.get(index + 1) == Some(&b'!') {
            let decl_start = index + 2;
            let is_doctype = bytes
                .get(decl_start..decl_start + 7)
                .is_some_and(|slice| slice.eq_ignore_ascii_case(b"doctype"))
                && bytes
                    .get(decl_start + 7)
                    .is_some_and(|&byte| is_html_space(byte) || byte == b'>');
            if is_doctype {
                if let Some(end) = find_declaration_or_tag_close(bytes, decl_start + 7) {
                    if template_depth == 0 && scan.doctype_end.is_none() {
                        scan.doctype_end = Some(end);
                    }
                    index = end;
                } else {
                    index = bytes.len();
                }
            } else {
                index = bytes[decl_start..]
                    .iter()
                    .position(|&byte| byte == b'>')
                    .map_or(bytes.len(), |close| decl_start + close + 1);
            }
            continue;
        }
        if bytes.get(index + 1) == Some(&b'?') {
            index = bytes[index + 2..]
                .iter()
                .position(|&byte| byte == b'>')
                .map_or(bytes.len(), |close| index + 2 + close + 1);
            continue;
        }
        if bytes.get(index + 1) == Some(&b'/') {
            if bytes.get(index + 2).is_some_and(u8::is_ascii_alphabetic) {
                let name_start = index + 2;
                let mut name_end = name_start;
                while name_end < bytes.len()
                    && !is_html_space(bytes[name_end])
                    && bytes[name_end] != b'/'
                    && bytes[name_end] != b'>'
                {
                    name_end += 1;
                }
                if html[name_start..name_end].eq_ignore_ascii_case("template") {
                    template_depth = template_depth.saturating_sub(1);
                }
                index = find_declaration_or_tag_close(bytes, name_end).unwrap_or(bytes.len());
            } else {
                index = bytes[index + 2..]
                    .iter()
                    .position(|&byte| byte == b'>')
                    .map_or(bytes.len(), |close| index + 2 + close + 1);
            }
            continue;
        }
        if bytes.get(index + 1).is_some_and(u8::is_ascii_alphabetic) {
            let Some(tag) = parse_start_tag(html, index) else {
                break;
            };
            if tag.name.eq_ignore_ascii_case("template") {
                template_depth += 1;
                index = tag.end;
                continue;
            }
            if template_depth == 0 {
                if tag.name.eq_ignore_ascii_case("base") && tag.has_effective_href {
                    scan.has_effective_base_href = true;
                    return scan;
                }
                if tag.name.eq_ignore_ascii_case("head") && scan.head_end.is_none() {
                    scan.head_end = Some(tag.end);
                } else if tag.name.eq_ignore_ascii_case("html") && scan.html_end.is_none() {
                    scan.html_end = Some(tag.end);
                }
            }
            if is_raw_text_tag(tag.name) {
                index = skip_raw_text_element(bytes, tag.end, tag.name);
            } else {
                index = tag.end;
            }
            continue;
        }
        index += 1;
    }

    scan
}

fn inject_root_base(html: &str) -> String {
    let scan = scan_html_for_base(html);
    if scan.has_effective_base_href {
        return html.to_owned();
    }
    if let Some(position) = scan.head_end {
        return format!(
            "{}<base href=\"/\">{}",
            &html[..position],
            &html[position..]
        );
    }
    let position = scan.html_end.or(scan.doctype_end).unwrap_or(0);
    format!(
        "{}<head><base href=\"/\"></head>{}",
        &html[..position],
        &html[position..]
    )
}

fn accepts_spa_fallback(request: &str, relative: &Path) -> bool {
    if relative.extension().is_some() {
        return false;
    }
    let accepts = request
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("accept"))
        .map(|(_, value)| value.trim())
        .collect::<Vec<_>>();
    if accepts.is_empty() {
        return true;
    }
    accepts
        .iter()
        .flat_map(|header| header.split(','))
        .any(|item| {
            let mut parts = item.split(';').map(str::trim);
            let mime = parts.next().unwrap_or_default();
            let zero_weight = parts.any(|param| {
                param
                    .strip_prefix("q=")
                    .or_else(|| param.strip_prefix("Q="))
                    .and_then(|q| q.parse::<f32>().ok())
                    == Some(0.0)
            });
            !zero_weight
                && (mime.eq_ignore_ascii_case("text/html")
                    || mime.eq_ignore_ascii_case("application/xhtml+xml")
                    || mime == "*/*")
        })
}

fn decode_path(path: &str) -> Result<PathBuf> {
    if !path.starts_with('/') {
        return Err("expected origin-relative path".into());
    }
    let mut decoded = Vec::new();
    let mut bytes = path.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes
                .next()
                .and_then(|byte| (byte as char).to_digit(16))
                .ok_or("invalid percent escape")?;
            let low = bytes
                .next()
                .and_then(|byte| (byte as char).to_digit(16))
                .ok_or("invalid percent escape")?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    let decoded = String::from_utf8(decoded).map_err(|e| e.to_string())?;
    if decoded.contains(['\\', ':', '\0']) {
        return Err("invalid path character".into());
    }
    let relative = PathBuf::from(decoded.trim_start_matches('/'));
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("path escaped the site".into());
    }
    Ok(if relative.as_os_str().is_empty() {
        PathBuf::from("index.html")
    } else {
        relative
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoded_traversal_and_windows_paths_cannot_escape_the_site() {
        for path in [
            "/../secret",
            "/%2e%2e/secret",
            "/a/%2E%2E/secret",
            "/D:/secret",
            "/a%5csecret",
            "/%00",
            "/%",
        ] {
            assert!(decode_path(path).is_err(), "{path}");
        }
        assert_eq!(
            decode_path("/some%20file.js").unwrap(),
            PathBuf::from("some file.js")
        );
    }

    fn request(root: &Path, request: &[u8], reload: bool) -> Vec<u8> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let request = String::from_utf8(request.to_vec())
            .unwrap()
            .replace("{port}", &address.port().to_string());
        let root = root.to_path_buf();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_nonblocking(true).unwrap();
            respond(
                &mut stream,
                &root,
                7,
                Some("<compiler error>"),
                reload,
                Deadlines::default(),
                &AtomicBool::new(false),
            )
            .unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        client.write_all(request.as_bytes()).unwrap();
        let mut bytes = Vec::new();
        client.read_to_end(&mut bytes).unwrap();
        worker.join().unwrap();
        bytes
    }

    #[test]
    fn real_http_serves_wasm_head_and_development_state_without_mutating_release_files() {
        let root = crate::test_support::Scratch::new();
        let html = "<html><body>app</body></html>";
        root.write("index.html", html);
        root.write("app.wasm", "wasm-bytes");
        let response = request(
            &root.0,
            b"GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            true,
        );
        assert!(
            String::from_utf8(response)
                .unwrap()
                .contains("/__glory_dev/reload.js")
        );
        assert_eq!(
            std::fs::read_to_string(root.0.join("index.html")).unwrap(),
            html
        );
        let response = request(
            &root.0,
            b"HEAD /app.wasm HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            false,
        );
        let response = String::from_utf8(response).unwrap();
        assert!(response.contains("Content-Type: application/wasm"));
        assert!(response.ends_with("\r\n\r\n"));
        let response = request(
            &root.0,
            b"GET /__glory_dev/state HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            true,
        );
        let response = String::from_utf8(response).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["revision"], 7);
        assert_eq!(json["error"], "<compiler error>");
    }

    #[test]
    fn real_http_negotiates_release_sidecars_and_head_but_keeps_reload_editable() {
        let root = crate::test_support::Scratch::new();
        let source = format!("<html><body>{}</body></html>", "中文 app ".repeat(100));
        root.write("index.html", &source);
        root.write("app.wasm", &"wasm-bytes".repeat(200));
        crate::compression::compress(&root.0).unwrap();
        for (accept, expected, suffix) in [("br, gzip", "br", "br"), ("br;q=0, gzip", "gzip", "gz")]
        {
            let compressed = std::fs::read(root.0.join(format!("index.html.{suffix}"))).unwrap();
            for method in ["GET", "HEAD"] {
                let response = request(
                    &root.0,
                    format!("{method} / HTTP/1.1\r\nHost: localhost:{{port}}\r\nAccept-Encoding: {accept}\r\n\r\n").as_bytes(),
                    false,
                );
                let split = response.windows(4).position(|p| p == b"\r\n\r\n").unwrap() + 4;
                let headers = std::str::from_utf8(&response[..split]).unwrap();
                assert!(headers.contains(&format!("Content-Encoding: {expected}\r\n")));
                assert!(headers.contains("Vary: Accept-Encoding\r\n"));
                assert!(headers.contains(&format!("Content-Length: {}\r\n", compressed.len())));
                let expected_body = if method == "GET" {
                    compressed.as_slice()
                } else {
                    &[]
                };
                assert_eq!(&response[split..], expected_body);
            }
        }
        for (headers, reload) in [
            ("", false),
            ("Accept-Encoding: gzip;q=0\r\n", false),
            ("Accept-Encoding: br, gzip\r\n", true),
        ] {
            let response = request(
                &root.0,
                format!("GET / HTTP/1.1\r\nHost: localhost:{{port}}\r\n{headers}\r\n").as_bytes(),
                reload,
            );
            let response = String::from_utf8(response).unwrap();
            assert!(!response.contains("Content-Encoding:"));
            let body = response.split_once("\r\n\r\n").unwrap().1;
            if reload {
                let script =
                    "<script type=\"module\" src=\"/__glory_dev/reload.js?revision=7\"></script>";
                assert_eq!(body.replace(script, ""), source);
            } else {
                assert_eq!(body, source);
            }
            assert_eq!(response.contains("/__glory_dev/reload.js"), reload);
        }
        let response = request(
            &root.0,
            b"GET /app.wasm HTTP/1.1\r\nHost: localhost:{port}\r\nAccept-Encoding: *;q=0\r\n\r\n",
            false,
        );
        assert!(response.starts_with(b"HTTP/1.1 406 Not Acceptable\r\n"));
    }

    #[test]
    fn http_authority_requires_the_listening_loopback_and_port() {
        let address = "127.0.0.1:8080".parse().unwrap();
        for host in ["localhost:8080", "LOCALHOST:8080", "127.0.0.1:8080"] {
            assert!(
                local_request(&format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"), address)
                    .is_some(),
                "{host}"
            );
        }
        for headers in [
            "",
            "Host: attacker.test:8080\r\n",
            "Host: localhost\r\n",
            "Host: localhost:80\r\n",
            "Host: 127.0.0.2:8080\r\n",
            "Host: [::1]:8080\r\n",
            "Host: localhost:8080@evil.test\r\n",
            "Host: localhost:8080/path\r\n",
            "Host: localhost:+8080\r\n",
            "Host: localhost:8080,evil.test\r\n",
            "Host: localhost.:8080\r\n",
            "Host: localhost:8080\r\nhOsT: localhost:8080\r\n",
            "Host : localhost:8080\r\n",
            " Host: localhost:8080\r\n",
            "Host: localhost:8080\r\n folded\r\n",
        ] {
            assert!(
                local_request(&format!("GET / HTTP/1.1\r\n{headers}\r\n"), address).is_none(),
                "{headers:?}"
            );
        }
        assert!(local_request("GET / HTTP/1.0\r\n\r\n", address).is_some());
        assert!(
            local_request(
                "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n",
                "127.0.0.1:80".parse().unwrap()
            )
            .is_some()
        );
        assert!(
            local_request(
                "GET / HTTP/1.1\r\nHost: [::1]:8080\r\n\r\n",
                "[::1]:8080".parse().unwrap()
            )
            .is_some()
        );
        for line in [
            "GET http://localhost:8080/ HTTP/1.1",
            "GET / HTTP/2",
            "GET / HTTP/1.1 extra",
            "GET  / HTTP/1.1",
        ] {
            assert!(
                local_request(&format!("{line}\r\nHost: localhost:8080\r\n\r\n"), address)
                    .is_none()
            );
        }
    }

    #[test]
    fn foreign_or_missing_host_cannot_read_files_or_compiler_state() {
        let root = crate::test_support::Scratch::new();
        root.write("index.html", "private application source");
        for path in ["/", "/__glory_dev/state", "/__glory_dev/reload.js"] {
            for host in [
                "",
                "Host: attacker.test:{port}\r\n",
                "Host: localhost:{port}\r\nHost: localhost:{port}\r\n",
            ] {
                let response = request(
                    &root.0,
                    format!("GET {path} HTTP/1.1\r\n{host}\r\n").as_bytes(),
                    true,
                );
                assert!(response.starts_with(b"HTTP/1.1 400 Bad Request\r\n"));
                let response = String::from_utf8(response).unwrap();
                assert!(
                    !response.contains("compiler error")
                        && !response.contains("private application source")
                );
            }
        }
    }

    #[test]
    fn continuously_dripping_headers_cannot_renew_the_absolute_deadline() {
        let root = crate::test_support::Scratch::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (done, result) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            done.send(respond(
                &mut stream,
                &root.0,
                1,
                None,
                false,
                Deadlines {
                    headers: Duration::from_millis(100),
                    response: Duration::from_secs(1),
                },
                &AtomicBool::new(false),
            ))
            .unwrap();
        });
        client.write_all(b"GET / HTTP/1.1\r\nX-Drip: ").unwrap();
        let watchdog = Instant::now() + Duration::from_secs(2);
        let outcome = loop {
            match result.recv_timeout(Duration::from_millis(10)) {
                Ok(outcome) => break outcome,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < watchdog => {
                    let _ = client.write_all(b"x");
                }
                other => {
                    drop(client);
                    worker.join().unwrap();
                    panic!("dripping request did not expire: {other:?}");
                }
            }
        };
        assert!(outcome.unwrap_err().contains("HTTP phase deadline"));
        worker.join().unwrap();
    }

    #[test]
    fn stalled_clients_do_not_block_new_state_requests_or_shutdown_and_admission_is_bounded() {
        let root = crate::test_support::Scratch::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mut connections = Connections::new(
            stop.clone(),
            Deadlines {
                headers: Duration::from_secs(30),
                response: Duration::from_secs(30),
            },
        );
        let mut stalled = TcpStream::connect(address).unwrap();
        stalled.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        connections
            .accept(&listener, &root.0, 1, None, true)
            .unwrap();
        assert_eq!(connections.workers.len(), 1);

        // The watch loop can publish a later revision while the first header
        // is still incomplete, and a normal request receives that new state.
        let mut normal = TcpStream::connect(address).unwrap();
        normal
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(
            normal,
            "GET /__glory_dev/state HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
            address.port()
        )
        .unwrap();
        connections
            .accept(&listener, &root.0, 12, Some("rebuilt"), true)
            .unwrap();
        let mut response = String::new();
        normal.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        let state: serde_json::Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(state, json!({"revision":12,"error":"rebuilt"}));

        let clients = (0..MAX_CONNECTIONS + 2)
            .map(|_| TcpStream::connect(address).unwrap())
            .collect::<Vec<_>>();
        connections
            .accept(&listener, &root.0, 12, None, true)
            .unwrap();
        assert_eq!(connections.workers.len(), MAX_CONNECTIONS);
        let (done, result) = std::sync::mpsc::channel();
        stop.store(true, Ordering::Release);
        let shutdown = std::thread::spawn(move || {
            drop(connections);
            done.send(()).unwrap();
        });
        result
            .recv_timeout(Duration::from_secs(2))
            .expect("stop must cancel pending socket reads");
        shutdown.join().unwrap();
        drop((clients, stalled));
    }

    #[test]
    fn a_nonreading_client_cannot_renew_the_response_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).unwrap();
        let (done, result) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut connection = Connection {
                socket: &mut stream,
                stop: &AtomicBool::new(false),
                deadline: Instant::now() + Duration::from_millis(100),
            };
            // Do not assume an OS-specific socket buffer size. Continuous
            // successful partial writes must not renew this response budget.
            let bytes = [b'x'; 65_536];
            loop {
                if let Err(error) = connection.write_all(&bytes) {
                    done.send(error.to_string()).unwrap();
                    break;
                }
            }
        });
        let outcome = result.recv_timeout(Duration::from_secs(2));
        drop(client);
        worker.join().unwrap();
        assert!(
            outcome
                .expect("response must expire")
                .contains("HTTP phase deadline")
        );
    }

    #[test]
    fn spa_routes_fall_back_to_index_html_while_missing_assets_and_api_accepts_stay_404() {
        let root = crate::test_support::Scratch::new();
        let html = "<html><head><link rel=\"stylesheet\" href=\"./theme.css\"></head><body>spa-shell<script type=\"module\">import init from './app.js';init();</script></body></html>";
        root.write("index.html", html);
        root.write("app.js", "export default function init() {}");
        root.write("app.wasm", "wasm-bytes");

        for headers in ["", "Accept: text/html,application/xhtml+xml,*/*;q=0.8\r\n"] {
            let response = String::from_utf8(request(
                &root.0,
                format!(
                    "GET /users/42/profile HTTP/1.1\r\nHost: localhost:{{port}}\r\n{headers}\r\n"
                )
                .as_bytes(),
                true,
            ))
            .unwrap();
            assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(response.contains("<head><base href=\"/\"><link rel=\"stylesheet\""));
            assert!(response.contains("spa-shell"));
            assert!(response.contains("/__glory_dev/reload.js"));
        }
        assert_eq!(
            std::fs::read_to_string(root.0.join("index.html")).unwrap(),
            html
        );
        let bootstrap = String::from_utf8(request(
            &root.0,
            b"GET /app.js HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            true,
        ))
        .unwrap();
        assert!(bootstrap.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(bootstrap.contains("export default function init() {}"));
        assert_eq!(
            inject_root_base("<!doctype html><html><body><header>Title</header></body></html>"),
            "<!doctype html><html><head><base href=\"/\"></head><body><header>Title</header></body></html>"
        );
        assert_eq!(
            inject_root_base(
                "<html><head><base target=\"_blank\"><script type=\"module\" src=\"./app.js\"></script></head></html>"
            ),
            "<html><head><base href=\"/\"><base target=\"_blank\"><script type=\"module\" src=\"./app.js\"></script></head></html>"
        );
        assert_eq!(
            inject_root_base(
                "<!-- <head><base href=\"/\"></head> --><html><head><script type=\"module\" src=\"./app.js\"></script></head></html>"
            ),
            "<!-- <head><base href=\"/\"></head> --><html><head><base href=\"/\"><script type=\"module\" src=\"./app.js\"></script></head></html>"
        );
        assert_eq!(
            inject_root_base(
                "<html><head><title><base href=\"/\"></title><base href=\"\"></head></html>"
            ),
            "<html><head><base href=\"/\"><title><base href=\"/\"></title><base href=\"\"></head></html>"
        );
        for existing in [
            "<html><head><base href=\"/\"></head></html>",
            "<html><head><base target=\"_blank\" HREF = '/sub/' ></head></html>",
            "<html><head><base href=/sub/></head></html>",
        ] {
            assert_eq!(inject_root_base(existing), existing);
        }

        let target_only = "<html><head><base target=\"_blank\"></head><body><script type=\"module\">import init from './app.js';init();</script></body></html>";
        root.write("index.html", target_only);
        let nested_target_only = String::from_utf8(request(
            &root.0,
            b"GET /users/42/profile HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n",
            true,
        ))
        .unwrap();
        assert!(nested_target_only.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(
            nested_target_only.contains("<head><base href=\"/\"><base target=\"_blank\"></head>")
        );

        for req in [
            "GET /missing.wasm HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: */*\r\n\r\n",
            "GET /missing.js HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: text/html\r\n\r\n",
            "GET /api/users HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: application/json\r\n\r\n",
        ] {
            let response = request(&root.0, req.as_bytes(), true);
            assert!(response.starts_with(b"HTTP/1.1 404 Not Found\r\n"), "{req}");
        }
    }
}
