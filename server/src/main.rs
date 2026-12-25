use rusqlite::{params, Connection, OpenFlags};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

mod index;
use index::{create_catalog_db, parse_args, run_index};

const INDEX_HTML: &str = r##"<!doctype html>
<html lang="pt-BR">
<head>
  <meta charset="utf-8">
  <title>Archive</title>
  <script src="https://unpkg.com/htmx.org@2.0.4"></script>
</head>
<body>
  <input
    type="search"
    name="q"
    placeholder="Buscar no acervo..."
    hx-get="/api/search"
    hx-trigger="keyup changed delay:200ms, load"
    hx-target="#results">
  <div id="results"></div>
  <div id="player"></div>
</body>
</html>
"##;

fn main() {
    let cli = parse_args(); // --root, --addr, --create-index, --run-index

    let archive_root = cli
        .root
        .canonicalize()
        .expect("raiz inválida");

    // Em bind mount ro, mantenha o banco fora da raiz ou em caminho gravável durante indexação.
    let db_path = archive_root.join("catalog.sqlite");

    if cli.create_index {
        let _ = create_catalog_db(&archive_root)
            .expect("falha ao criar catalog.sqlite");
        if !cli.run_index {
            return;
        }
    }

    if cli.run_index {
        let indexed = run_index(&archive_root)
            .expect("falha ao executar indexação");
        eprintln!("indexados {indexed} itens em {}", db_path.display());
    }

    let db_conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("falha ao abrir sqlite");
    let db = Arc::new(Mutex::new(db_conn));

    let server = Server::http(&cli.addr)
        .expect("falha ao iniciar tiny_http");

    for req in server.incoming_requests() {
        let root = archive_root.clone();
        let db = Arc::clone(&db);
        std::thread::spawn(move || handle_request(req, &root, &db));
    }
}



fn handle_request(req: Request, archive_root: &Path, db: &Arc<Mutex<Connection>>) {
    let raw_url = req.url().to_string();
    let (path, query) = match raw_url.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_url.as_str(), ""),
    };

    match (req.method(), path) {
        (&Method::Get, "/") => {
            let mut resp = Response::from_string(INDEX_HTML);
            resp.add_header(header("Content-Type", "text/html; charset=utf-8"));
            let _ = req.respond(resp);
        }
        (&Method::Get, "/api/search") => {
            let q_raw = extract_query_param(query, "q");
            let q = percent_decode_plus(&q_raw);
            let html = search_items(db, &q);
            let mut resp = Response::from_string(html);
            resp.add_header(header("Content-Type", "text/html; charset=utf-8"));
            let _ = req.respond(resp);
        }
        (&Method::Get, p) if p.starts_with("/files/") => {
            serve_file(req, archive_root, &p["/files/".len()..]);
        }
        _ => {
            let _ = req.respond(Response::empty(StatusCode(404)));
        }
    }
}

fn encode_path_segments(rel_path: &str) -> String {
    rel_path
        .split('/')
        .map(|seg| {
            let mut out = String::with_capacity(seg.len());
            for b in seg.bytes() {
                match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9'
                    | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                    _ => out.push_str(&format!("%{:02X}", b)),
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn search_items(db: &Arc<Mutex<Connection>>, q: &str) -> String {
    let conn = db.lock().unwrap();
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return "<ul></ul>".to_string();
    }

    let normalized = trimmed.replace('\\', "/").trim_matches('/').to_string();
    let escaped = normalized.replace('%', "\\%").replace('_', "\\_");
    let contains = format!("%{escaped}%");
    let folder_prefix = format!("{escaped}/%");

    let mut stmt = match conn.prepare(
        "SELECT slug, title, kind, rel_path
         FROM items
         WHERE title LIKE ?1 ESCAPE '\\'
            OR REPLACE(rel_path, '\\', '/') LIKE ?1 ESCAPE '\\'
            OR root_collection LIKE ?1 ESCAPE '\\'
         ORDER BY
            CASE
                WHEN REPLACE(rel_path, '\\', '/') LIKE ?2 ESCAPE '\\' THEN 0
                WHEN title LIKE ?1 ESCAPE '\\' THEN 1
                ELSE 2
            END,
            title
         LIMIT 100",
    ) {
        Ok(s) => s,
        Err(_) => return "<p>Erro na consulta.</p>".to_string(),
    };

    let rows = stmt.query_map(params![contains, folder_prefix], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    });

    let mut out = String::from("<ul>");
    if let Ok(iter) = rows {
        for row in iter.flatten() {
            let (slug, title, kind, rel_path) = row;
            let clean_rel = rel_path.trim_start_matches('/').trim_end_matches('/');
            let encoded_rel = encode_path_segments(clean_rel);
            let src = if kind == "wget_mirror" {
                format!("/files/{encoded_rel}/index.html")
            } else {
                format!("/files/{encoded_rel}")
            };
            out.push_str(&format!(
                "<li><a href=\"{}\" target=\"player-frame\">{}</a> ({}, {})</li>",
                escape_html(&src),
                escape_html(&title),
                escape_html(&kind),
                escape_html(&slug),
            ));
        }
    }
    out.push_str("</ul>");
    out
}


fn serve_file(req: Request, archive_root: &Path, rel: &str) {
    let decoded_rel = percent_decode_raw(rel);
    let clean_rel = Path::new(&decoded_rel);
    if clean_rel.components().any(|c| matches!(c, Component::ParentDir)) {
        let _ = req.respond(Response::empty(StatusCode(403)));
        return;
    }

    let root_canon = match archive_root.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            let _ = req.respond(Response::empty(StatusCode(500)));
            return;
        }
    };

    let candidate = root_canon.join(clean_rel);
    let real_path = match candidate.canonicalize() {
        Ok(p) if p.starts_with(&root_canon) => p,
        _ => {
            let _ = req.respond(Response::empty(StatusCode(404)));
            return;
        }
    };

    let final_path = if real_path.is_dir() {
        let idx = real_path.join("index.html");
        match idx.canonicalize() {
            Ok(p) if p.starts_with(&root_canon) && p.is_file() => p,
            _ => {
                let _ = req.respond(Response::empty(StatusCode(403)));
                return;
            }
        }
    } else {
        real_path
    };

    let mut file = match File::open(&final_path) {
        Ok(f) => f,
        Err(_) => {
            let _ = req.respond(Response::empty(StatusCode(404)));
            return;
        }
    };

    let len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => {
            let _ = req.respond(Response::empty(StatusCode(500)));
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
                let mut resp = Response::new(StatusCode(206), vec![], limited, Some(chunk_len as usize), None);
                resp.add_header(header("Content-Type", mime));
                resp.add_header(header("Accept-Ranges", "bytes"));
                resp.add_header(header("Content-Range", &format!("bytes {start}-{end}/{len}")));
                let _ = req.respond(resp);
                return;
            }
        }
    }

    let mut resp = Response::from_file(File::open(&final_path).unwrap());
    resp.add_header(header("Content-Type", mime));
    resp.add_header(header("Accept-Ranges", "bytes"));
    let _ = req.respond(resp);
}

fn parse_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: u64 = s.parse().ok()?;
    let end: u64 = if e.is_empty() { total.saturating_sub(1) } else { e.parse().ok()? };
    if start > end || end >= total {
        return None;
    }
    Some((start, end))
}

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

fn percent_decode_plus(s: &str) -> String {
    let replaced = s.replace('+', " ");
    percent_decode_raw(&replaced)
}



fn guess_mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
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

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}