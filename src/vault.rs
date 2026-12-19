//! Local, opt-in backlinks. Only identifiers and paths survive parsing. Nothing
//! from this index belongs in a reference, chat context or sync batch.
use crate::db::{read_connection, required, text};
use anyhow::{Context, Result, ensure};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, Instant, SystemTime},
};

#[derive(Default, Deserialize, Serialize)]
struct Config {
    #[serde(default)]
    vaults: Vec<Vault>,
}

#[derive(Deserialize, Serialize)]
struct Vault {
    path: PathBuf,
    enabled: bool,
    #[serde(default)]
    exclude: Vec<String>,
}

fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).context("Invalid Obsidian configuration")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
pub(crate) struct Index {
    scans: HashMap<PathBuf, Scan>,
}

impl Index {
    pub fn call(&mut self, method: &str, a: &Value, db: &Path) -> Result<Value> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .context("No config directory")?;
        self.run(method, a, db, &base)
    }

    fn run(&mut self, method: &str, a: &Value, db: &Path, base: &Path) -> Result<Value> {
        let path = base.join("omabib/obsidian.json");
        let mut config: Config = load(&path)?;
        if method == "vault_backlinks" && !config.vaults.iter().any(|v| v.enabled) {
            self.scans.clear();
            return Ok(json!({"configured":false,"items":[]}));
        }
        let registered: Value = load(&base.join("obsidian/obsidian.json"))?;
        let mut roots = BTreeMap::new();
        if let Some(vaults) = registered["vaults"].as_object() {
            for (id, v) in vaults {
                let root = PathBuf::from(text(v, "path"));
                if root.is_absolute() {
                    roots.insert(root, id);
                }
            }
        }
        if method == "vault_configure" {
            let root = PathBuf::from(required(a, "path")?);
            let enabled = a["enabled"].as_bool().context("Expected enabled flag")?;
            ensure!(
                !enabled || roots.contains_key(&root),
                "Unknown Obsidian vault"
            );
            if let Some(v) = config.vaults.iter_mut().find(|v| v.path == root) {
                v.enabled = enabled;
            } else {
                config.vaults.push(Vault {
                    path: root.clone(),
                    enabled,
                    exclude: vec![],
                });
            }
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(&mut tmp, &config)?;
            tmp.persist(&path)?;
            self.scans.remove(&root);
        }
        let enabled: BTreeMap<_, _> = config
            .vaults
            .iter()
            .filter(|v| v.enabled)
            .map(|v| (v.path.clone(), v))
            .collect();
        self.scans
            .retain(|p, _| enabled.contains_key(p) && roots.contains_key(p));
        if method != "vault_backlinks" {
            let paths: std::collections::BTreeSet<_> = roots.keys().chain(enabled.keys()).collect();
            let vaults = paths
                .into_iter()
                .map(|p| {
                    json!({
                        "path":p,
                        "name":p.file_name().unwrap_or_default().to_string_lossy(),
                        "enabled":enabled.contains_key(p)
                    })
                })
                .collect::<Vec<_>>();
            return Ok(json!({"vaults":vaults}));
        }
        let paper = Paper::get(db, required(a, "ref_id")?)?;
        let mut items = vec![];
        let mut incomplete = false;
        for (root, vault) in enabled {
            let Some(id) = roots.get(&root) else {
                incomplete = true;
                continue;
            };
            let scan = self.scans.entry(root.clone()).or_default();
            if a["refresh"] == true
                || scan.exclude != vault.exclude
                || scan
                    .updated
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
            {
                scan.update(&root, &vault.exclude)?;
            }
            incomplete |= scan.incomplete;
            for (file, entry) in &scan.notes {
                let (strong, matches) = entry.mentions.matches(&paper);
                if matches.is_empty() {
                    continue;
                }
                let rel = file.to_string_lossy();
                let url = format!(
                    "obsidian://open?vault={}&file={}",
                    utf8_percent_encode(id, NON_ALPHANUMERIC),
                    utf8_percent_encode(&rel, NON_ALPHANUMERIC)
                );
                let canvas = file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("canvas"));
                items.push(json!({
                    "vault":root.file_name().unwrap_or_default().to_string_lossy(),
                    "path":rel,
                    "title":file.file_stem().unwrap_or_default().to_string_lossy(),
                    "kind":if canvas { "canvas" } else { "note" },
                    "strength":if strong { "strong" } else { "weak" },
                    "matches":matches,
                    "obsidian_url":url
                }));
            }
        }
        items.sort_by(|a, b| {
            (text(a, "strength"), text(a, "title"), text(a, "path")).cmp(&(
                text(b, "strength"),
                text(b, "title"),
                text(b, "path"),
            ))
        });
        Ok(json!({"configured":true,"items":items,"incomplete":incomplete}))
    }
}

struct Paper {
    id: String,
    key: String,
    doi: String,
    arxiv: String,
    paths: HashSet<PathBuf>,
    hashes: HashSet<String>,
}
impl Paper {
    fn get(db: &Path, id: &str) -> Result<Self> {
        let c = read_connection(db)?;
        let (id, key, fields): (String, String, String) = c.query_row(
            "SELECT id,citekey,fields FROM refs WHERE id=?1 OR citekey=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let fields: Value = serde_json::from_str(&fields)?;
        let mut paper = Self {
            id,
            key,
            doi: crate::recognize::dois(text(&fields, "doi"))
                .into_iter()
                .next()
                .unwrap_or_default(),
            arxiv: crate::alphaxiv::arxiv_id(&fields).unwrap_or_default(),
            paths: HashSet::new(),
            hashes: HashSet::new(),
        };
        let mut stmt = c.prepare(
            "SELECT path,fingerprint FROM attachments WHERE ref_id=? AND file_type='pdf'",
        )?;
        let mut rows = stmt.query([&paper.id])?;
        while let Some(r) = rows.next()? {
            paper.paths.insert(PathBuf::from(r.get::<_, String>(0)?));
            if let Some(hash) = r.get::<_, Option<String>>(1)? {
                paper.hashes.insert(hash);
            }
        }
        Ok(paper)
    }
}

#[derive(Default)]
struct Mentions {
    ids: HashSet<String>,
    keys: HashSet<String>,
    dois: HashSet<String>,
    frontmatter_doi: Option<String>,
    arxiv: HashSet<String>,
    pdfs: HashSet<PathBuf>,
    hashes: HashSet<String>,
}
impl Mentions {
    fn matches(&self, p: &Paper) -> (bool, Vec<&'static str>) {
        let mut labels = vec![];
        if self.ids.contains(&p.id) {
            labels.push("Link")
        }
        if self.keys.contains(&p.key) {
            labels.push("@key")
        }
        if !self.pdfs.is_disjoint(&p.paths) || !self.hashes.is_disjoint(&p.hashes) {
            labels.push("PDF")
        }
        let explicit = self.frontmatter_doi.as_ref() == Some(&p.doi);
        let strong = !labels.is_empty() || explicit;
        if explicit || self.dois.contains(&p.doi) {
            labels.push("DOI")
        }
        if self.arxiv.contains(&p.arxiv) {
            labels.push("arXiv")
        }
        (strong, labels)
    }
    fn pdf(&mut self, s: &str) {
        let raw = s.split(['#', '?', '|']).next().unwrap_or("").trim();
        let decoded =
            percent_decode_str(raw.strip_prefix("file://").unwrap_or(raw)).decode_utf8_lossy();
        if decoded.to_ascii_lowercase().ends_with(".pdf") {
            self.pdfs.insert(PathBuf::from(decoded.as_ref()));
        }
    }
    fn parse(&mut self, s: &str) {
        static LINK: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)omabib://(?:pdf|ref)/([a-f0-9-]{36})\b").unwrap());
        static KEY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|[^\w@])@([\w:.+/-]+)").unwrap());
        static ARXIV: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\b([0-9]{4}\.[0-9]{4,5})(?:v[0-9]+)?\b").unwrap());
        static FILE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:\[\[|\]\(<?|\bfile://)([^\]\n<>]*?\.pdf)(?:[?#|>\]\)\s]|$)")
                .unwrap()
        });
        for c in LINK.captures_iter(s) {
            self.ids.insert(c[1].to_ascii_lowercase());
        }
        for c in KEY.captures_iter(s) {
            self.keys
                .insert(c[1].trim_end_matches(['.', ':']).to_string());
        }
        for c in ARXIV.captures_iter(s) {
            self.arxiv.insert(c[1].to_string());
        }
        for c in FILE.captures_iter(s) {
            self.pdf(&c[1]);
        }
        self.dois.extend(crate::recognize::dois(s));
        for line in s.lines() {
            for token in line.split('`').skip(1).step_by(2) {
                if token.len() < 256 && !token.contains(char::is_whitespace) {
                    self.keys.insert(token.to_string());
                }
            }
        }
    }
    fn read(file: &Path, s: &str) -> Result<Self> {
        let mut m = Self::default();
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("canvas"))
        {
            let canvas: Value = serde_json::from_str(s)?;
            for node in canvas["nodes"].as_array().context("No canvas nodes")? {
                match text(node, "type") {
                    "file" => m.pdf(text(node, "file")),
                    "text" => m.parse(text(node, "text")),
                    "link" => m.parse(text(node, "url")),
                    _ => {}
                }
            }
        } else {
            if let Some(key) = file
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix('@'))
            {
                m.keys.insert(key.into());
            }
            if s.lines().next().is_some_and(|l| l.trim() == "---") {
                for line in s.lines().skip(1).take_while(|l| l.trim() != "---") {
                    if let Some((k, v)) = line.split_once(':') {
                        let v = v.trim().trim_matches(['"', '\'']);
                        match k.trim() {
                            "citekey" => {
                                m.keys.insert(v.trim_start_matches('@').to_owned());
                            }
                            "doi" => {
                                m.frontmatter_doi = crate::recognize::dois(v).into_iter().next();
                            }
                            "omabib" => {
                                m.ids.insert(v.to_ascii_lowercase());
                            }
                            _ => {}
                        }
                    }
                }
            }
            m.parse(s);
        }
        Ok(m)
    }
}

type Stamp = (SystemTime, u64);
struct Note {
    stamp: Stamp,
    mentions: Mentions,
}

#[derive(Default)]
struct Scan {
    updated: Option<Instant>,
    exclude: Vec<String>,
    incomplete: bool,
    notes: BTreeMap<PathBuf, Note>,
    hashes: HashMap<PathBuf, (Stamp, String)>,
}

// Resolve ../ links lexically so the lookup never has to follow a symlink.
fn relative_pdf(note: &Path, link: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut path = note.parent()?.to_owned();
    for part in link.components() {
        match part {
            Component::CurDir => (),
            Component::Normal(name) => path.push(name),
            Component::ParentDir if path.pop() => (),
            _ => return None,
        }
    }
    Some(path)
}

impl Scan {
    fn update(&mut self, root: &Path, exclude: &[String]) -> Result<()> {
        let patterns = exclude
            .iter()
            .map(|s| glob::Pattern::new(s))
            .collect::<Result<Vec<_>, _>>()?;
        let mut old = std::mem::take(self);
        self.exclude = exclude.to_vec();
        let mut pdfs = HashMap::new();
        let mut names = HashMap::new();
        let mut dirs = vec![PathBuf::new()];
        let mut count = 0;
        'walk: while let Some(dir) = dirs.pop() {
            let Ok(entries) = fs::read_dir(root.join(&dir)) else {
                self.incomplete = true;
                continue;
            };
            for entry in entries {
                count += 1;
                if count > 50000 {
                    self.incomplete = true;
                    break 'walk;
                }
                let Ok(entry) = entry else {
                    self.incomplete = true;
                    continue;
                };
                let name = entry.file_name();
                let file = dir.join(&name);
                if name.as_encoded_bytes().starts_with(b".")
                    || patterns.iter().any(|p| p.matches_path(&file))
                {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    self.incomplete = true;
                    continue;
                };
                // DirEntry::metadata does not follow symlinks.
                if meta.is_dir() {
                    dirs.push(file);
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                let Ok(time) = meta.modified() else {
                    self.incomplete = true;
                    continue;
                };
                let stamp = (time, meta.len());
                let ext = file.extension().unwrap_or_default().to_ascii_lowercase();
                if ext == "pdf" {
                    names
                        .entry(name)
                        .and_modify(|v| *v = None)
                        .or_insert_with(|| Some(file.clone()));
                    pdfs.insert(file, stamp);
                    continue;
                }
                if ext != "md" && ext != "canvas" {
                    continue;
                }
                if meta.len() > 2 * 1024 * 1024 {
                    self.incomplete = true;
                    continue;
                }
                let note = old.notes.remove(&file).filter(|n| n.stamp == stamp);
                if let Some(note) = note {
                    self.notes.insert(file, note);
                    continue;
                }
                let read = || -> Result<Note> {
                    let mut body = String::new();
                    fs::File::open(entry.path())?
                        .take(2 * 1024 * 1024)
                        .read_to_string(&mut body)?;
                    Ok(Note {
                        stamp,
                        mentions: Mentions::read(&file, &body)?,
                    })
                };
                match read() {
                    Ok(note) => {
                        self.notes.insert(file, note);
                    }
                    Err(_) => self.incomplete = true,
                }
            }
        }
        // Resolve links only against files enumerated inside this vault. Never open
        // a path supplied by Markdown or a canvas, even for an absolute file URL.
        for (file, note) in &mut self.notes {
            note.mentions.hashes.clear();
            for link in &note.mentions.pdfs {
                let relative = relative_pdf(file, link);
                let target = link.strip_prefix(root).unwrap_or(link);
                let resolved = if pdfs.contains_key(target) {
                    target
                } else if let Some(relative) = &relative
                    && pdfs.contains_key(relative)
                {
                    relative
                } else if link.components().count() == 1
                    && let Some(Some(unique)) = names.get(link.as_os_str())
                {
                    unique
                } else {
                    continue;
                };
                let stamp = pdfs[resolved];
                if !self.hashes.contains_key(resolved) {
                    let cached = old.hashes.remove(resolved).filter(|(s, _)| *s == stamp);
                    let hash = match cached {
                        Some((_, hash)) => hash,
                        None => match crate::attachments::inspect(&root.join(resolved)) {
                            Ok(h) => h,
                            Err(_) => {
                                self.incomplete = true;
                                continue;
                            }
                        },
                    };
                    self.hashes.insert(resolved.to_owned(), (stamp, hash));
                }
                note.mentions.hashes.insert(self.hashes[resolved].1.clone());
            }
        }
        self.updated = Some(Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_refresh_and_disable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        let root = base.join("Lab");
        let db = base.join("library.db");
        let lib = crate::db::Library::open_with_vocabulary(&db, false)?;
        let paper=lib.call("import_bibtex",&json!({"bibtex":"@article{sample,title={Sample},doi={10.1234/Example},eprint={2312.12345v1}}"}))?;
        let id = paper["items"][0]["id"].as_str().unwrap();
        let query = json!({"ref_id":id,"refresh":true});
        fs::create_dir_all(root.join("Group"))?;
        fs::create_dir_all(base.join("obsidian"))?;
        fs::write(
            base.join("obsidian/obsidian.json"),
            json!({"vaults":{"abc":{"path":root}}}).to_string(),
        )?;
        fs::write(
            root.join("Group/A & B.md"),
            format!("Secret text [link](omabib://pdf/{id}?page=7&hl=abc) [@sample, p. 7]"),
        )?;
        fs::write(
            root.join("Article.md"),
            "https://doi.org/10.1234/example. arXiv:2312.12345v3",
        )?;
        fs::write(
            root.join("Ignore.md"),
            "@sampleExtra someone@sample.net 2312.123456 10.1234/examples",
        )?;
        fs::write(root.join(".private.md"), "@sample")?;
        std::os::unix::fs::symlink(root.join(".private.md"), root.join("outside.md"))?;
        let mut idx = Index::default();
        let mut call = |method: &str, a: &Value| idx.run(method, a, &db, base);
        assert_eq!(call("vault_backlinks", &query)?["configured"], false);
        assert_eq!(
            call("vault_config", &json!({}))?["vaults"][0]["enabled"],
            false
        );
        assert!(!base.join("omabib/obsidian.json").exists());
        assert!(call("vault_configure", &json!({"path":base,"enabled":true})).is_err());
        call("vault_configure", &json!({"path":root,"enabled":true}))?;
        let result = call("vault_backlinks", &query)?;
        assert!(!result.to_string().contains("Secret text"));
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 2, "{result}");
        assert_eq!(items[0]["matches"], json!(["Link", "@key"]));
        assert_eq!(
            items[0]["obsidian_url"],
            "obsidian://open?vault=abc&file=Group%2FA%20%26%20B%2Emd"
        );
        assert_eq!(items[1]["strength"], "weak");
        assert_eq!(items[1]["matches"], json!(["DOI", "arXiv"]));
        fs::remove_file(root.join("Article.md"))?;
        fs::write(root.join("Group/A & B.md"), "New text")?;
        assert_eq!(call("vault_backlinks", &query)?["items"], json!([]));
        call("vault_configure", &json!({"path":root,"enabled":false}))?;
        assert_eq!(call("vault_backlinks", &query)?["configured"], false);
        assert!(idx.scans.is_empty());
        Ok(())
    }

    #[test]
    fn note_metadata_and_citation_boundaries() -> Result<()> {
        let note = Mentions::read(
            Path::new("@fromName.md"),
            "---\ncitekey: 'front'\ndoi: https://doi.org/10.1234/EXAMPLE\n---\n[@x; @y] `token` someone@example.com [file](file:///home/user/a%20b.pdf#page=2)",
        )?;
        for key in ["fromName", "front", "x", "y", "token"] {
            assert!(note.keys.contains(key));
        }
        assert!(!note.keys.contains("example.com"));
        assert_eq!(note.frontmatter_doi.as_deref(), Some("10.1234/example"));
        assert!(note.pdfs.contains(Path::new("/home/user/a b.pdf")));
        Ok(())
    }

    #[test]
    fn canvas_and_linked_copies_are_matched_by_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("docs"))?;
        let pdf = root.join("docs/A B.pdf");
        fs::write(&pdf, b"%PDF-1.4 example")?;
        let hash = crate::attachments::inspect(&pdf)?;
        fs::write(
            root.join("Board.canvas"),
            json!({"nodes":[
                {"type":"text","text":"[@sample]"},
                {"type":"file","file":"docs/A B.pdf"},
                {"type":"link","url":"omabib://ref/22334455-6677-8899-aaaa-112233445566"}
            ]})
            .to_string(),
        )?;
        fs::write(root.join("Other.md"), "[[A B.pdf#page=1]]")?;
        fs::write(root.join("Page.md"), "[paper](docs/A%20B.pdf)")?;
        fs::write(root.join("Hidden.md"), "@sample")?;
        let mut scan = Scan::default();
        scan.update(root, &["Hid*.md".into()])?;
        assert_eq!(scan.notes.len(), 3);
        for n in scan.notes.values() {
            assert!(n.mentions.hashes.contains(&hash));
        }
        let board = &scan.notes[Path::new("Board.canvas")].mentions;
        assert!(board.ids.contains("22334455-6677-8899-aaaa-112233445566"));
        assert!(board.keys.contains("sample"));
        assert_eq!(scan.hashes.len(), 1);
        fs::write(pdf, b"%PDF-1.4 completely different")?;
        scan.update(root, &[])?;
        assert!(
            scan.notes
                .values()
                .all(|n| !n.mentions.hashes.contains(&hash))
        );
        assert_eq!(scan.notes.len(), 4);
        Ok(())
    }
}
