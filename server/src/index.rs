use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use rusqlite::{params, Connection, Transaction};

pub const ROOT_COLLECTIONS: [&str; 10] = [
    "films",
    "misc",
    "personal",
    "software",
    "websites",
    "documents",
    "images",
    "music",
    "shareware",
    "video",
];

#[derive(Debug, Default)]
pub struct CliArgs {
    pub root: PathBuf,
    pub addr: String,
    pub create_index: bool,
    pub run_index: bool,
}

pub fn parse_args() -> CliArgs {
    let mut args = CliArgs {
        root: PathBuf::from("/srv/archive"),
        addr: "0.0.0.0:8080".to_string(),
        create_index: false,
        run_index: false,
    };

    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--create-index" => args.create_index = true,
            "--run-index" => args.run_index = true,
            "--root" => {
                if let Some(v) = it.next() {
                    args.root = PathBuf::from(v);
                }
            }
            "--addr" => {
                if let Some(v) = it.next() {
                    args.addr = v;
                }
            }
            _ => {}
        }
    }
    args
}

pub fn create_catalog_db(root: &Path) -> rusqlite::Result<Connection> {
    let db_path = root.join("catalog.sqlite");
    let conn = Connection::open(&db_path)?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        CREATE TABLE IF NOT EXISTS items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slug TEXT NOT NULL UNIQUE,
            title TEXT NOT NULL,
            kind TEXT NOT NULL,
            root_collection TEXT NOT NULL,
            rel_path TEXT NOT NULL,
            entry_rel_path TEXT NOT NULL,
            is_dir INTEGER NOT NULL DEFAULT 0,
            size_bytes INTEGER NOT NULL DEFAULT 0,
            tags_text TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS idx_items_root_collection ON items(root_collection);
        CREATE INDEX IF NOT EXISTS idx_items_title ON items(title);
        CREATE INDEX IF NOT EXISTS idx_items_tags ON items(tags_text);
        ",
    )?;
    Ok(conn)
}

pub fn sanitize_and_tokenize(name: &str) -> (String, Vec<String>) {
    let lower = name.to_lowercase();
    let mut tags = BTreeSet::new();

    for part in lower.split(|c: char| matches!(c, '-' | '_' | ' ' | ':')) {
        let cleaned: String = part
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '.')
            .collect();
        let trimmed = cleaned.trim_matches('.');
        if !trimmed.is_empty() {
            tags.insert(trimmed.to_string());
        }
    }

    let tag_vec: Vec<String> = tags.into_iter().collect();
    let sanitized_title = if tag_vec.is_empty() {
        lower.trim().to_string()
    } else {
        tag_vec.join(" ")
    };

    (sanitized_title, tag_vec)
}

pub fn run_index(root: &Path) -> Result<usize, String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("raiz inválida {}: {e}", root.display()))?;

    let mut conn = create_catalog_db(&canonical_root)
        .map_err(|e| format!("falha ao criar catalog.sqlite: {e}"))?;

    let tx = conn
        .transaction()
        .map_err(|e| format!("falha ao iniciar transação: {e}"))?;

    // Opcional: limpar entradas antigas antes de reindexar por completo
    tx.execute("DELETE FROM items", [])
        .map_err(|e| format!("falha ao limpar items: {e}"))?;

    let mut count = 0usize;
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

    for &collection in &ROOT_COLLECTIONS {
        let col_dir = canonical_root.join(collection);
        let real_col = match col_dir.canonicalize() {
            Ok(p) if p.is_dir() => p,
            _ => continue, // pasta primordial ausente no disco
        };

        let mut col_tags = BTreeSet::new();
        col_tags.insert(collection.to_string());

        walk_collection(
            &tx,
            &canonical_root,
            &real_col,
            collection,
            PathBuf::from(collection),
            &mut col_tags,
            &mut visited_dirs,
            &mut count,
        )?;
    }

    tx.commit()
        .map_err(|e| format!("falha no commit do índice: {e}"))?;
    Ok(count)
}

fn walk_collection(
    tx: &Transaction<'_>,
    canonical_root: &Path,
    current_real: &Path,
    root_collection: &str,
    rel_path: PathBuf,
    inherited_tags: &mut BTreeSet<String>,
    visited_dirs: &mut HashSet<PathBuf>,
    count: &mut usize,
) -> Result<(), String> {
    let real_key = current_real.to_path_buf();
    if !visited_dirs.insert(real_key) {
        return Ok(()); // evita ciclo de symlink
    }

    let entries = match fs::read_dir(current_real) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };

    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') || file_name == "catalog.sqlite" {
            continue;
        }

        let child_rel = rel_path.join(&file_name);
        let child_real = match entry.path().canonicalize() {
            Ok(p) => p,
            Err(_) => continue, // symlink quebrado
        };

        let (sanitized_name, name_tags) = sanitize_and_tokenize(&file_name);
        let mut next_tags = inherited_tags.clone();
        next_tags.extend(name_tags.iter().cloned());

        if child_real.is_dir() {
            let index_file = child_real.join("index.html");
            let is_mirror = root_collection == "websites" && index_file.is_file();

            if is_mirror {
                let rel_str = child_rel.to_string_lossy().replace('\\', "/");
                let entry_str = format!("{rel_str}/index.html");
                let slug = rel_str.replace('/', "--");
                let tags_text = next_tags.iter().cloned().collect::<Vec<_>>().join(" ");

                upsert_item(
                    tx,
                    &slug,
                    &sanitized_name,
                    "wget_mirror",
                    root_collection,
                    &rel_str,
                    &entry_str,
                    1,
                    0,
                    &tags_text,
                )?;
                *count += 1;
            }

            // Continua descendo mesmo em espelhos (ou só em subpastas) para indexar ativos/subpáginas se quiser
            let mut sub_tags = next_tags;
            walk_collection(
                tx,
                canonical_root,
                &child_real,
                root_collection,
                child_rel,
                &mut sub_tags,
                visited_dirs,
                count,
            )?;
        } else if child_real.is_file() {
            let meta = match fs::metadata(&child_real) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let rel_str = child_rel.to_string_lossy().replace('\\', "/");
            let slug = rel_str.replace('/', "--");
            let kind = classify_kind(root_collection, &child_real);
            let tags_text = next_tags.iter().cloned().collect::<Vec<_>>().join(" ");

            upsert_item(
                tx,
                &slug,
                &sanitized_name,
                kind,
                root_collection,
                &rel_str,
                &rel_str,
                0,
                meta.len() as i64,
                &tags_text,
            )?;
            *count += 1;
        }
    }

    visited_dirs.remove(current_real);
    Ok(())
}

fn classify_kind(root_collection: &str, path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match root_collection {
        "video" | "films" => "video",
        "images" => "image",
        "websites" if matches!(ext.as_str(), "html" | "htm") => "wget_mirror",
        _ => match ext.as_str() {
            "mp4" | "webm" | "mkv" | "avi" | "mov" => "video",
            "png" | "jpg" | "jpeg" | "webp" | "gif" => "image",
            _ => "file",
        },
    }
}

fn upsert_item(
    tx: &Transaction<'_>,
    slug: &str,
    title: &str,
    kind: &str,
    root_collection: &str,
    rel_path: &str,
    entry_rel_path: &str,
    is_dir: i64,
    size_bytes: i64,
    tags_text: &str,
) -> Result<(), String> {
    tx.execute(
        "
        INSERT INTO items (
            slug, title, kind, root_collection, rel_path, entry_rel_path, is_dir, size_bytes, tags_text
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        ON CONFLICT(slug) DO UPDATE SET
            title = excluded.title,
            kind = excluded.kind,
            root_collection = excluded.root_collection,
            rel_path = excluded.rel_path,
            entry_rel_path = excluded.entry_rel_path,
            is_dir = excluded.is_dir,
            size_bytes = excluded.size_bytes,
            tags_text = excluded.tags_text
        ",
        params![
            slug,
            title,
            kind,
            root_collection,
            rel_path,
            entry_rel_path,
            is_dir,
            size_bytes,
            tags_text,
        ],
    )
    .map_err(|e| format!("upsert falhou para {rel_path}: {e}"))?;
    Ok(())
}