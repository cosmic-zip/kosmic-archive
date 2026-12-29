use rusqlite::{Connection, OpenFlags, params};
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

mod index;
use index::{create_catalog_db, parse_args, run_index};

/// Returns the `web` directory at the repository root.
///
/// `Cargo.toml` lives in `server/`, so `CARGO_MANIFEST_DIR` points to `server/`;
/// we go up one level to reach the repo root and join `web`. The
/// `KOSMIC_WEB_DIR` environment variable overrides this path.
fn web_root() -> PathBuf {
    std::env::var("KOSMIC_WEB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")))
                .join("web")
        })
}

/// Formats the current instant as `YYYY-MM-DDTHH:MM:SSZ` (UTC) without external deps.
fn iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);

    let (y, mo, d) = civil_from_days(days as i64);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, m, s)
}

/// Converts days since 1970-01-01 into (year, month, day) via Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Emits a log line to stderr with a UTC timestamp and level.
fn log(level: &str, msg: &str) {
    eprintln!("[{}] [{}] {}", iso_timestamp(), level, msg);
}

/// Emits an informational log line.
fn log_info(msg: &str) {
    log("INFO", msg);
}

/// Emits an error log line.
fn log_error(msg: &str) {
    log("ERROR", msg);
}

/// Prints the server help text and exits.
fn print_help() {
    println!(
        "kosmic-server — archive HTTP server\n\
         \n\
         USAGE:\n\
         \tkosmic-server [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \t--root <DIR>       Archive root to serve (required)\n\
         \t--addr <HOST:PORT> Listen address (default: 127.0.0.1:8080)\n\
         \t--create-index     Create catalog.sqlite before starting\n\
         \t--run-index        Run indexing before starting the server\n\
         \t-h, --help, help   Show this help and exit\n\
         \n\
         ENVIRONMENT:\n\
         \tKOSMIC_WEB_DIR     Override the web folder (default: <repo>/web)\n"
    );
}

/// Returns `true` if any command-line argument requests help.
fn wants_help() -> bool {
    std::env::args()
        .skip(1)
        .any(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
}

/// Entry point: parses CLI, optionally indexes, then starts the HTTP server.
fn main() {
    if wants_help() {
        print_help();
        return;
    }

    let cli = parse_args();

    let archive_root = cli.root.canonicalize().expect("invalid root");
    let db_path = archive_root.join("catalog.sqlite");
    let web_dir = web_root();

    log_info(&format!("root            = {}", archive_root.display()));
    log_info(&format!("db_path         = {}", db_path.display()));
    log_info(&format!("web_root        = {}", web_dir.display()));
    log_info(&format!("addr            = {}", cli.addr));
    log_info(&format!("create_index    = {}", cli.create_index));
    log_info(&format!("run_index       = {}", cli.run_index));

    if cli.create_index {
        let _ = create_catalog_db(&archive_root).expect("failed to create catalog.sqlite");
        log_info("catalog.sqlite created");
        if !cli.run_index {
            log_info("create-index requested without run-index; exiting");
            return;
        }
    }

    if cli.run_index {
        let indexed = run_index(&archive_root).expect("failed to run indexing");
        log_info(&format!("indexed {} items into {}", indexed, db_path.display()));
    }

    let db_conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
    .expect("failed to open sqlite");
    let db = Arc::new(Mutex::new(db_conn));

    let server = Server::http(&cli.addr).expect("failed to start tiny_http");
    log_info(&format!("HTTP server listening on http://{}", cli.addr));

    for req in server.incoming_requests() {
        let root = archive_root.clone();
        let db = Arc::clone(&db);
        std::thread::spawn(move || handle_request(req, &root, &db));
    }
}

/// Responds to the request and logs origin IP, method, URL, status, and duration in ms.
///
/// Generic over any `Read` body so both in-memory (`Cursor<Vec<u8>>`) and
/// streaming (`File`) responses go through the same logging path.
fn respond_logged<R: Read>(
    req: Request,
    method: &Method,
    url: &str,
    started: Instant,
    resp: Response<R>,
) {
    let status = resp.status_code().0;
    let remote = req
        .remote_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let elapsed = started.elapsed().as_millis();
    let _ = req.respond(resp);
    log_info(&format!(
        "{} {} -> {} ({} ms) ip={}",
        method, url, status, elapsed, remote
    ));
}

/// Responds with an empty body and logs the corresponding line.
fn respond_empty_logged(req: Request, method: &Method, url: &str, started: Instant, status: StatusCode) {
    let remote = req
        .remote_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let elapsed = started.elapsed().as_millis();
    let _ = req.respond(Response::empty(status));
    log_info(&format!(
        "{} {} -> {} ({} ms) ip={}",
        method, url, status.0, elapsed, remote
    ));
}

/// Routes an HTTP request to the appropriate handler.
fn handle_request(req: Request, archive_root: &Path, db: &Arc<Mutex<Connection>>) {
    let started = Instant::now();
    let method = req.method().clone();
    let raw_url = req.url().to_string();
    let (path, query) = match raw_url.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_url.as_str(), ""),
    };

    match (&method, path) {
        (&Method::Get, "/") => {
            serve_web_file_logged(req, &method, &raw_url, started, "index.html");
        }
        (&Method::Get, "/api/search") => {
            let q = percent_decode_plus(&extract_query_param(query, "q"));
            let collection = percent_decode_plus(&extract_query_param(query, "collection"));
            let scope = extract_query_param(query, "scope");
            let page: usize = extract_query_param(query, "page")
                .parse()
                .unwrap_or(1)
                .max(1);
            let limit: usize = extract_query_param(query, "limit")
                .parse()
                .unwrap_or(50)
                .clamp(1, 200);

            let json = search_items_json(db, &q, &collection, &scope, page, limit);
            let mut resp = Response::from_string(json);
            resp.add_header(header("Content-Type", "application/json; charset=utf-8"));
            respond_logged(req, &method, &raw_url, started, resp);
        }
        (&Method::Get, "/api/browse") => {
            let rel = percent_decode_raw(&extract_query_param(query, "path"));
            let page: usize = extract_query_param(query, "page")
                .parse()
                .unwrap_or(1)
                .max(1);
            let limit: usize = extract_query_param(query, "limit")
                .parse()
                .unwrap_or(100)
                .clamp(1, 500);

            let json = browse_dir_json(archive_root, &rel, page, limit);
            let mut resp = Response::from_string(json);
            resp.add_header(header("Content-Type", "application/json; charset=utf-8"));
            respond_logged(req, &method, &raw_url, started, resp);
        }
        (&Method::Get, p) if p.starts_with("/files/") => {
            serve_file_logged(
                req,
                &method,
                &raw_url,
                started,
                archive_root,
                &p["/files/".len()..],
            );
        }
        (&Method::Get, p) => {
            let clean = p.trim_start_matches('/');
            if clean.is_empty() || clean.starts_with("api/") {
                respond_empty_logged(req, &method, &raw_url, started, StatusCode(404));
                return;
            }
            serve_web_file_logged(req, &method, &raw_url, started, clean);
        }
        _ => {
            respond_empty_logged(req, &method, &raw_url, started, StatusCode(405));
        }
    }
}

/// Maps a file extension to its `Content-Type`.
fn content_type_for_ext(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// Serves a static file from the `web` folder, logging the response.
fn serve_web_file_logged(
    req: Request,
    method: &Method,
    url: &str,
    started: Instant,
    rel_path: &str,
) {
    let root = web_root();
    let Ok(root_canon) = root.canonicalize() else {
        respond_empty_logged(req, method, url, started, StatusCode(404));
        return;
    };

    let clean = rel_path.trim_start_matches('/');
    let rel = Path::new(clean);
    if rel
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        respond_empty_logged(req, method, url, started, StatusCode(403));
        return;
    }

    let candidate = root_canon.join(rel);
    let Ok(target) = candidate.canonicalize() else {
        respond_empty_logged(req, method, url, started, StatusCode(404));
        return;
    };

    if !target.starts_with(&root_canon) || !target.is_file() {
        respond_empty_logged(req, method, url, started, StatusCode(403));
        return;
    }

    match fs::read(&target) {
        Ok(bytes) => {
            let mut resp = Response::from_data(bytes);
            resp.add_header(header("Content-Type", content_type_for_ext(&target)));
            respond_logged(req, method, url, started, resp);
        }
        Err(_) => {
            respond_empty_logged(req, method, url, started, StatusCode(500));
        }
    }
}

/// Serves a file from the archive root, with Range support and logging.
fn serve_file_logged(
    req: Request,
    method: &Method,
    url: &str,
    started: Instant,
    archive_root: &Path,
    rel: &str,
) {
    let decoded_rel = percent_decode_raw(rel);
    let clean_rel = Path::new(&decoded_rel);
    if clean_rel
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        respond_empty_logged(req, method, url, started, StatusCode(403));
        return;
    }

    let root_canon = match archive_root.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            respond_empty_logged(req, method, url, started, StatusCode(500));
            return;
        }
    };

    let candidate = root_canon.join(clean_rel);
    let real_path = match candidate.canonicalize() {
        Ok(p) if p.starts_with(&root_canon) => p,
        _ => {
            respond_empty_logged(req, method, url, started, StatusCode(404));
            return;
        }
    };

    let final_path = if real_path.is_dir() {
        let idx = real_path.join("index.html");
        match idx.canonicalize() {
            Ok(p) if p.starts_with(&root_canon) && p.is_file() => p,
            _ => {
                respond_empty_logged(req, method, url, started, StatusCode(403));
                return;
            }
        }
    } else {
        real_path
    };

    let mut file = match File::open(&final_path) {
        Ok(f) => f,
        Err(_) => {
            respond_empty_logged(req, method, url, started, StatusCode(404));
            return;
        }
    };

    let len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => {
            respond_empty_logged(req, method, url, started, StatusCode(500));
            return;
        }
    };

    let mime = guess_mime(&final_path);
    let range_val = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());

    if let Some(range_header) = range_val {
        if let Some((start, end)) = parse_byte_range(&range_header, len) {
            let chunk_len = end - start + 1;
            if file.seek(SeekFrom::Start(start)).is_ok() {
                let limited = file.take(chunk_len);
                let mut resp = Response::new(
                    StatusCode(206),
                    vec![],
                    limited,
                    Some(chunk_len as usize),
                    None,
                );
                resp.add_header(header("Content-Type", mime));
                resp.add_header(header("Accept-Ranges", "bytes"));
                resp.add_header(header(
                    "Content-Range",
                    &format!("bytes {start}-{end}/{len}"),
                ));
                respond_logged(req, method, url, started, resp);
                return;
            }
        }
    }

    let mut resp = match File::open(&final_path) {
        Ok(f) => Response::from_file(f),
        Err(_) => {
            respond_empty_logged(req, method, url, started, StatusCode(404));
            return;
        }
    };
    resp.add_header(header("Content-Type", mime));
    resp.add_header(header("Accept-Ranges", "bytes"));
    respond_logged(req, method, url, started, resp);
}

/// Parses a `Range: bytes=start-end` header within the file bounds.
fn parse_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: u64 = s.parse().ok()?;
    let end: u64 = if e.is_empty() {
        total.saturating_sub(1)
    } else {
        e.parse().ok()?
    };
    if start > end || end >= total {
        return None;
    }
    Some((start, end))
}

/// Extracts and decodes a query-string parameter.
fn extract_query_param(query: &str, key: &str) -> String {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return percent_decode_plus(v);
            }
        }
    }
    String::new()
}

/// Runs the search against the `items` table and returns paginated JSON.
fn search_items_json(
    db: &Arc<Mutex<Connection>>,
    q: &str,
    collection: &str,
    scope: &str,
    page: usize,
    limit: usize,
) -> String {
    let conn = db.lock().unwrap();
    let trimmed = q.trim();
    let normalized = trimmed.replace('\\', "/").trim_matches('/').to_string();
    let escaped = normalized.replace('%', "\\%").replace('_', "\\_");
    let contains = format!("%{escaped}%");
    let folder_prefix = format!("{escaped}/%");

    let mut where_clauses: Vec<String> = Vec::new();
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();

    if !trimmed.is_empty() {
        let p_contains = binds.len() + 1;
        binds.push(contains.clone().into());
        where_clauses.push(format!(
            "(title LIKE ?{p} ESCAPE '\\' OR REPLACE(rel_path, '\\', '/') LIKE ?{p} ESCAPE '\\' OR root_collection LIKE ?{p} ESCAPE '\\')",
            p = p_contains
        ));
    }

    let col = collection.trim();
    if !col.is_empty() && col != "all" {
        let p = binds.len() + 1;
        binds.push(col.to_string().into());
        where_clauses.push(format!("root_collection = ?{p}"));
    }

    match scope {
        "folder" => where_clauses.push("kind = 'wget_mirror'".to_string()),
        "file" => where_clauses.push("kind != 'wget_mirror'".to_string()),
        _ => {}
    }

    let where_sql = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM items {where_sql}");
    let total: usize = conn
        .query_row(&count_sql, rusqlite::params_from_iter(binds.iter()), |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize;

    let total_pages = total.div_ceil(limit).max(1);
    let offset = (page - 1).saturating_mul(limit);

    let order_sql = if !trimmed.is_empty() {
        let p_prefix = binds.len() + 1;
        binds.push(folder_prefix.into());
        format!(
            "ORDER BY CASE WHEN REPLACE(rel_path, '\\', '/') LIKE ?{p_prefix} ESCAPE '\\' THEN 0 ELSE 1 END, rel_path"
        )
    } else {
        "ORDER BY rel_path".to_string()
    };

    let p_limit = binds.len() + 1;
    let p_offset = binds.len() + 2;
    binds.push((limit as i64).into());
    binds.push((offset as i64).into());

    let query_sql = format!(
        "SELECT slug, title, kind, rel_path FROM items {where_sql} {order_sql} LIMIT ?{p_limit} OFFSET ?{p_offset}"
    );

    let mut stmt = match conn.prepare(&query_sql) {
        Ok(s) => s,
        Err(_) => return "{\"error\":\"query_failed\"}".to_string(),
    };

    let rows = match stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    }) {
        Ok(iter) => iter,
        Err(_) => return "{\"error\":\"query_failed\"}".to_string(),
    };

    let mut items = Vec::new();
    for (slug, title, kind, rel_path) in rows.flatten() {
        let clean_rel = rel_path.trim_start_matches('/').trim_end_matches('/');
        let encoded_rel = encode_path_segments(clean_rel);
        let url = if kind == "wget_mirror" {
            format!("/files/{encoded_rel}/index.html")
        } else {
            format!("/files/{encoded_rel}")
        };
        items.push(format!(
            "{{\"slug\":\"{}\",\"title\":\"{}\",\"kind\":\"{}\",\"rel_path\":\"{}\",\"url\":\"{}\"}}",
            escape_json(&slug),
            escape_json(&title),
            escape_json(&kind),
            escape_json(clean_rel),
            escape_json(&url),
        ));
    }

    format!(
        "{{\"items\":[{}],\"page\":{},\"limit\":{},\"total\":{},\"total_pages\":{}}}",
        items.join(","),
        page,
        limit,
        total,
        total_pages
    )
}

/// Lists a directory of the archive, paginated, returning JSON.
fn browse_dir_json(archive_root: &Path, raw_rel: &str, page: usize, limit: usize) -> String {
    let root_canon = match archive_root.canonicalize() {
        Ok(p) => p,
        Err(_) => return "{\"error\":\"invalid_root\"}".to_string(),
    };

    let clean = raw_rel.replace('\\', "/").trim_matches('/').to_string();
    let rel_path = Path::new(&clean);
    if rel_path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        return "{\"error\":\"path_forbidden\"}".to_string();
    }

    let target = if clean.is_empty() {
        root_canon.clone()
    } else {
        match root_canon.join(rel_path).canonicalize() {
            Ok(p) if p.starts_with(&root_canon) => p,
            _ => return "{\"error\":\"not_found\"}".to_string(),
        }
    };

    let entries = match fs::read_dir(&target) {
        Ok(e) => e,
        Err(_) => return "{\"error\":\"read_failed\"}".to_string(),
    };

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let entry_rel = if clean.is_empty() {
            name.clone()
        } else {
            format!("{clean}/{name}")
        };
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);

        if is_dir {
            dirs.push((name, entry_rel));
        } else {
            let url = format!("/files/{}", encode_path_segments(&entry_rel));
            files.push((name, entry_rel, url));
        }
    }

    dirs.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

    let parent = if clean.is_empty() {
        String::new()
    } else {
        clean
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default()
    };

    enum Entry {
        Dir(String, String),
        File(String, String, String),
    }

    let mut entries_all: Vec<Entry> = Vec::with_capacity(dirs.len() + files.len());
    for (name, path) in dirs {
        entries_all.push(Entry::Dir(name, path));
    }
    for (name, path, url) in files {
        entries_all.push(Entry::File(name, path, url));
    }

    let total = entries_all.len();
    let total_pages = total.div_ceil(limit).max(1);
    let page = page.min(total_pages);
    let start = (page - 1).saturating_mul(limit);
    let end = start.saturating_add(limit).min(total);

    let mut page_dirs = Vec::new();
    let mut page_files = Vec::new();
    for entry in &entries_all[start..end] {
        match entry {
            Entry::Dir(name, path) => page_dirs.push(format!(
                "{{\"name\":\"{}\",\"path\":\"{}\"}}",
                escape_json(name),
                escape_json(path)
            )),
            Entry::File(name, path, url) => page_files.push(format!(
                "{{\"name\":\"{}\",\"path\":\"{}\",\"url\":\"{}\"}}",
                escape_json(name),
                escape_json(path),
                escape_json(url)
            )),
        }
    }

    format!(
        "{{\"path\":\"{}\",\"parent\":\"{}\",\"page\":{},\"limit\":{},\"total\":{},\"total_pages\":{},\"dirs\":[{}],\"files\":[{}]}}",
        escape_json(&clean),
        escape_json(&parent),
        page,
        limit,
        total,
        total_pages,
        page_dirs.join(","),
        page_files.join(",")
    )
}

/// Encodes each segment of a relative path for safe URL use.
fn encode_path_segments(rel_path: &str) -> String {
    rel_path
        .split('/')
        .map(|seg| {
            let mut out = String::with_capacity(seg.len());
            for b in seg.bytes() {
                match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        out.push(b as char)
                    }
                    _ => out.push_str(&format!("%{:02X}", b)),
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Escapes a string to be embedded in a JSON literal.
fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Decodes percent-encoding without treating `+` as a space.
fn percent_decode_raw(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes percent-encoding treating `+` as a space (form-urlencoded).
fn percent_decode_plus(s: &str) -> String {
    let replaced = s.replace('+', " ");
    percent_decode_raw(&replaced)
}

/// Infers the MIME type from the extension of a file served from the archive.
fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Builds an HTTP header from name and value.
fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}