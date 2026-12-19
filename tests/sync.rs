//! Several libraries syncing through one shared folder, as separate computers would.
use omabib::db::{Library, read_connection};
use omabib::sync::records;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

fn blob_path(key: &str, pdf: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "pdfs/{key}-{:x}.pdf",
        Sha256::digest(std::fs::read(pdf).unwrap())
    )
}

fn one_page_pdf(path: &Path, text: &str) {
    let content = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET\n").into_bytes();
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).into_bytes(), content, b"\nendstream".to_vec()].concat(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut data = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    for (i, object) in objects.iter().enumerate() {
        offsets.push(data.len());
        data.extend(format!("{} 0 obj\n", i + 1).bytes());
        data.extend(object);
        data.extend(b"\nendobj\n");
    }
    let xref = data.len();
    data.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        data.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    data.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    std::fs::write(path, data).unwrap();
}

struct Computer {
    _dir: tempfile::TempDir,
    lib: Library,
}

impl Computer {
    fn new(shared: &Path) -> Computer {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_with_vocabulary(dir.path().join("library.db"), false).unwrap();
        lib.call("sync_connect", &json!({"provider":"folder","path":shared}))
            .unwrap();
        Computer { _dir: dir, lib }
    }
    fn call(&self, method: &str, a: Value) -> Value {
        self.lib
            .call(method, &a)
            .unwrap_or_else(|e| panic!("{method}: {e:#}"))
    }
    fn sync(&self) -> Value {
        self.call("sync_now", json!({}))
    }
    fn import(&self, bibtex: &str) -> String {
        self.call("import_bibtex", json!({"bibtex":bibtex}))["items"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
    fn note(&self, ref_id: &str, body: &str) -> String {
        self.call(
            "add_note",
            json!({"ref_id":ref_id,"project_id":null,"body":body,"provenance":"human"}),
        )["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
    fn edit_note(&self, id: &str, body: &str) {
        let c = read_connection(&self.lib.path).unwrap();
        let n = omabib::db::note(&c, id).unwrap();
        self.call(
            "update_note",
            json!({"id":id,"expected_revision":n["revision"],"body":body,"provenance":"human","project_id":n["project_id"]}),
        );
    }
    fn delete_ref(&self, id: &str) {
        let p = self.call("delete_reference_preview", json!({"id":id}));
        self.call(
            "delete_reference",
            json!({"id":id,"expected_revision":p["revision"],"confirm_citekey":p["citekey"],
                "expected_notes":p["note_count"],"expected_attachments":p["attachment_count"],
                "idempotency_key":format!("del-{id}-{}", uuid::Uuid::new_v4())}),
        );
    }
    fn count(&self, sql: &str) -> i64 {
        read_connection(&self.lib.path)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }
    /// Every synced record, as other computers should see it.
    fn dump(&self) -> BTreeMap<(String, String), Value> {
        let c = read_connection(&self.lib.path).unwrap();
        let mut out = BTreeMap::new();
        for kind in records::KINDS {
            for key in records::keys(&c, kind).unwrap() {
                let mut r = records::read(&c, kind, &key).unwrap().unwrap();
                // Revision counters and timestamps of the local copy are not synced facts.
                r.remove("updated_at");
                out.insert((kind.to_string(), key), Value::Object(r));
            }
        }
        out
    }
}

/// Syncs round after round until nobody sends or receives anything.
fn settle(computers: &[&Computer]) {
    for _ in 0..10 {
        let mut quiet = true;
        for c in computers {
            let r = c.sync();
            quiet &= r["sent"] == 0 && r["received"] == 0;
        }
        if quiet {
            return;
        }
    }
    panic!("the computers kept exchanging changes");
}

fn assert_same(a: &Computer, b: &Computer) {
    let (da, db) = (a.dump(), b.dump());
    let only_a: Vec<_> = da.iter().filter(|(k, _)| !db.contains_key(*k)).collect();
    let only_b: Vec<_> = db.iter().filter(|(k, _)| !da.contains_key(*k)).collect();
    let differ: Vec<_> = da
        .iter()
        .filter_map(|(k, v)| db.get(k).filter(|w| *w != v).map(|w| (k, v, w)))
        .collect();
    assert!(
        only_a.is_empty() && only_b.is_empty() && differ.is_empty(),
        "only on the first: {only_a:#?}\nonly on the second: {only_b:#?}\ndiffering: {differ:#?}"
    );
}

#[test]
fn two_computers_share_a_library_through_a_folder() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{okafor_sparse_2026,title={Sparse attention is enough},doi={10.1/sparse},year={2026}}");
    let note = a.note(&rid, "Table 2 is the headline result.");
    let project = a.call(
        "create_project",
        json!({"name":"GRL","description":"reading list"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    a.call(
        "associate",
        json!({"ref_id":rid,"project_id":project,"labels":["core"]}),
    );
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "Sparse attention is enough");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    a.call(
        "add_visual_note",
        json!({"ref_id":rid,"project_id":null,"body":"The key figure","provenance":"human","source_pdf":pdf,"page":1,
            "rect_pt":{"x":72,"y":80,"width":200,"height":40}}),
    );

    // The first computer starts the shared library; nothing new is left to send.
    let status = a.call("sync_start", json!({"mode":"new"}));
    assert_eq!(status["configured"], true);
    assert_eq!(status["pending"], 0, "{status}");
    for f in [
        "library.json",
        "devices",
        "snapshots",
        &blob_path("okafor_sparse_2026", &pdf),
        "clips",
    ] {
        assert!(
            shared.path().join("Omabib").join(f).exists(),
            "{f} in the folder"
        );
    }

    // A second computer joins with an empty library.
    let b = Computer::new(shared.path());
    let seen = b.call("sync_inspect", json!({}));
    assert_eq!(seen["exists"], true);
    assert_eq!(seen["counts"]["references"], 1);
    b.call("sync_start", json!({"mode":"join"}));
    assert_same(&a, &b);
    assert_eq!(
        b.count("SELECT count(*) FROM note_images WHERE length(data) > 100"),
        1,
        "the clip image came along"
    );
    // The PDF downloads when opened, keeps its content and lets the clip find it again.
    assert_eq!(
        b.count("SELECT count(*) FROM attachments WHERE path LIKE 'omabib-sync:%'"),
        1
    );
    let got = b.call("get_pdf", json!({"ref_id":rid,"download":false}));
    assert_eq!(got["source"], "cloud");
    assert_eq!(
        std::fs::read(got["path"].as_str().unwrap()).unwrap(),
        std::fs::read(&pdf).unwrap()
    );
    assert_eq!(
        b.count("SELECT count(*) FROM note_images WHERE source_pdf LIKE '%.pdf'"),
        1
    );
    b.sync();
    assert_same(&a, &b);

    // Edits flow both ways.
    b.edit_note(&note, "Table 2 is the headline result (edited on B).");
    b.sync();
    let before = a.count("SELECT count(*) FROM notes");
    a.sync();
    assert_eq!(a.count("SELECT count(*) FROM notes"), before);
    let c = read_connection(&a.lib.path).unwrap();
    assert_eq!(
        omabib::db::note(&c, &note).unwrap()["body"],
        "Table 2 is the headline result (edited on B)."
    );
    let hits = a.call("search", json!({"query":"edited"}));
    assert!(
        hits.to_string().contains(&rid),
        "the search index follows applied edits: {hits}"
    );

    // The same note edited on both before syncing: the later edit wins
    // everywhere and the other is kept as one copy.
    a.edit_note(&note, "Edited on A.");
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.edit_note(&note, "Edited on B, later.");
    settle(&[&a, &b]);
    assert_same(&a, &b);
    let c = read_connection(&a.lib.path).unwrap();
    assert_eq!(
        omabib::db::note(&c, &note).unwrap()["body"],
        "Edited on B, later."
    );
    assert_eq!(
        a.count("SELECT count(*) FROM notes WHERE body='Edited on A.'"),
        1
    );
    assert_eq!(
        a.count("SELECT count(*) FROM sync_conflicts WHERE kind='note_copy'"),
        1
    );
    assert_eq!(b.count("SELECT count(*) FROM sync_conflicts"), 0);
    let conflict = a.call("sync_conflicts", json!({}))["conflicts"][0].clone();
    a.call(
        "sync_resolve",
        json!({"id":conflict["id"],"action":"keep_other"}),
    );
    settle(&[&a, &b]);
    assert_eq!(
        b.count("SELECT count(*) FROM notes WHERE body='Edited on A.'"),
        0,
        "the copy's removal syncs"
    );
    assert_same(&a, &b);

    // A deletion wins; edits made here after it are kept for Restore.
    let other = a.import("@article{lindqvist_tides_2024,title={Tidal coupling},year={2024}}");
    let other_note = a.note(&other, "Useful methods section.");
    settle(&[&a, &b]);
    a.delete_ref(&other);
    a.sync();
    std::thread::sleep(std::time::Duration::from_millis(5));
    b.edit_note(&other_note, "Useful methods section, and Table 3.");
    b.sync();
    a.sync();
    assert_eq!(
        b.count(&format!("SELECT count(*) FROM refs WHERE id='{other}'")),
        0
    );
    let conflicts = b.call("sync_conflicts", json!({}))["conflicts"].clone();
    assert_eq!(conflicts.as_array().unwrap().len(), 1, "{conflicts}");
    assert_eq!(conflicts[0]["kind"], "deleted");
    let restored = b.call(
        "sync_resolve",
        json!({"id":conflicts[0]["id"],"action":"restore"}),
    );
    assert!(restored["ref_id"].is_string());
    settle(&[&a, &b]);
    assert_eq!(
        a.count("SELECT count(*) FROM notes WHERE body='Useful methods section, and Table 3.'"),
        1
    );
    assert_same(&a, &b);
    assert_eq!(a.count("SELECT count(*) FROM sync_outbox"), 0);
}

#[test]
fn shared_citekeys_and_dois_settle_the_same_way_everywhere() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));

    // The same paper added on both before syncing: both stay, the lower ID shows the DOI.
    let ra = a.import("@article{smith_same_2024,title={Same paper},doi={10.9/same}}");
    let na = a.note(&ra, "Note from A");
    let rb =
        b.import("@article{smith_same_2024b,title={Same paper, B's metadata},doi={10.9/same}}");
    let nb = b.note(&rb, "Note from B");
    // Different papers that happen to share a citation key.
    a.import("@article{chen_models_2025,title={Lattice models},doi={10.9/lattice}}");
    b.import("@article{chen_models_2025,title={Opinion models},doi={10.9/opinion}}");
    // Projects with one name become one.
    a.call("create_project", json!({"name":"Thesis"}));
    b.call("create_project", json!({"name":"Thesis"}));
    settle(&[&a, &b]);
    assert_same(&a, &b);
    let (low, high) = if ra < rb { (&ra, &rb) } else { (&rb, &ra) };
    for c in [&a, &b] {
        assert_eq!(
            c.count(&format!(
                "SELECT count(*) FROM refs WHERE id='{low}' AND doi='10.9/same'"
            )),
            1
        );
        assert_eq!(
            c.count(&format!(
                "SELECT count(*) FROM refs WHERE id='{high}' AND doi IS NULL"
            )),
            1
        );
        assert_eq!(
            c.count("SELECT count(*) FROM refs WHERE citekey='chen_models_2025'"),
            1
        );
        assert_eq!(
            c.count("SELECT count(*) FROM refs WHERE citekey LIKE 'chen_models_2025_%'"),
            1
        );
        assert_eq!(
            c.count("SELECT count(*) FROM projects WHERE name='Thesis'"),
            1
        );
        assert_eq!(
            c.count(&format!(
                "SELECT count(*) FROM sync_conflicts WHERE kind='duplicate' AND ref_id='{high}'"
            )),
            1,
            "the possible duplicate is pointed out"
        );
        let conn = read_connection(&c.lib.path).unwrap();
        assert_eq!(omabib::db::note(&conn, &na).unwrap()["ref_id"], ra.as_str());
        assert_eq!(omabib::db::note(&conn, &nb).unwrap()["ref_id"], rb.as_str());
    }
    // Deleting the reference that shows the DOI hands it to the other, everywhere.
    a.delete_ref(low);
    settle(&[&a, &b]);
    assert_same(&a, &b);
    for c in [&a, &b] {
        assert_eq!(
            c.count(&format!(
                "SELECT count(*) FROM refs WHERE id='{high}' AND doi='10.9/same'"
            )),
            1
        );
    }
}

/// A tiny deterministic random source for the fuzz test.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn ids(c: &Computer, sql: &str) -> Vec<String> {
    let conn = read_connection(&c.lib.path).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

#[test]
fn three_computers_agree_after_random_edits_and_syncs() {
    for seed in [7u64, 1234, 99991] {
        let shared = tempfile::tempdir().unwrap();
        let a = Computer::new(shared.path());
        a.import("@article{seed_paper,title={Seed}}");
        a.call("sync_start", json!({"mode":"new"}));
        let b = Computer::new(shared.path());
        b.call("sync_start", json!({"mode":"join"}));
        let c = Computer::new(shared.path());
        c.import("@article{local_only,title={Only on C},doi={10.5/c}}");
        c.call("sync_start", json!({"mode":"merge"}));
        let all = [&a, &b, &c];
        let mut rng = Rng(seed);
        for step in 0..150 {
            let who = all[rng.below(3)];
            let refs = ids(who, "SELECT id FROM refs ORDER BY id");
            let notes = ids(who, "SELECT id FROM notes ORDER BY id");
            let projects = ids(who, "SELECT id FROM projects ORDER BY id");
            let pick = |rng: &mut Rng, v: &Vec<String>| {
                (!v.is_empty()).then(|| v[rng.below(v.len())].clone())
            };
            let result: anyhow::Result<Value> = match rng.below(10) {
                0 | 1 => {
                    let key = ["alpha", "beta", "gamma", "delta"][rng.below(4)];
                    let doi = ["", "10.1/x", "10.1/y", "10.1/z"][rng.below(4)];
                    let doi = if doi.is_empty() { String::new() } else { format!(",doi={{{doi}}}") };
                    who.lib.call("import_bibtex", &json!({"bibtex":format!("@article{{{key}_{step},title={{Paper {step}}}{doi}}}")}))
                }
                2 | 3 => match pick(&mut rng, &refs) {
                    Some(r) => who.lib.call("add_note", &json!({"ref_id":r,"project_id":null,"body":format!("note {step}"),"provenance":"human"})),
                    None => continue,
                },
                4 | 5 => match pick(&mut rng, &notes) {
                    Some(n) => {
                        let conn = read_connection(&who.lib.path).unwrap();
                        let cur = omabib::db::note(&conn, &n).unwrap();
                        who.lib.call("update_note", &json!({"id":n,"expected_revision":cur["revision"],"body":format!("edit {step}"),"provenance":"human","project_id":cur["project_id"]}))
                    }
                    None => continue,
                },
                6 => match pick(&mut rng, &refs) {
                    Some(r) => {
                        who.delete_ref(&r);
                        Ok(Value::Null)
                    }
                    None => continue,
                },
                7 => {
                    let name = ["P1", "P2"][rng.below(2)];
                    who.lib.call("create_project", &json!({"name":name}))
                }
                8 => match (pick(&mut rng, &refs), pick(&mut rng, &projects)) {
                    (Some(r), Some(p)) => who.lib.call("associate", &json!({"ref_id":r,"project_id":p,"labels":[format!("l{step}")]})),
                    _ => continue,
                },
                _ => who.lib.call("sync_now", &json!({})),
            };
            // Some random edits are refused (a taken project name); that's fine.
            let _ = result;
        }
        settle(&all);
        assert_same(&a, &b);
        assert_same(&a, &c);
        for x in all {
            assert_eq!(
                x.count("SELECT count(*) FROM sync_outbox"),
                0,
                "seed {seed}: nothing left to send"
            );
            let dupes = x.count("SELECT count(*) FROM (SELECT doi FROM refs WHERE doi IS NOT NULL GROUP BY doi HAVING count(*)>1)");
            assert_eq!(dupes, 0);
        }
        // A computer joining now from the snapshot and the batches agrees too.
        let d = Computer::new(shared.path());
        d.call("sync_start", json!({"mode":"join"}));
        settle(&[&d]);
        assert_same(&a, &d);
    }
}

/// The same library shared through rclone (its local backend stands in for a
/// cloud account). Skipped when rclone isn't installed.
#[test]
fn two_computers_share_a_library_through_rclone() {
    if omabib::sync::store::rclone_binary().is_none() {
        eprintln!("rclone not installed; skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let remote_dir = dir.path().join("cloud");
    std::fs::create_dir_all(&remote_dir).unwrap();
    let config = dir.path().join("rclone.conf");
    std::fs::write(
        &config,
        format!(
            "[shared]\ntype = alias\nremote = {}\n",
            remote_dir.display()
        ),
    )
    .unwrap();
    // The only test in this binary that reads this variable.
    unsafe { std::env::set_var("OMABIB_RCLONE_CONFIG", &config) };
    let join = |c: &Computer| {
        c.call(
            "sync_connect",
            json!({"provider":"rclone","remote":"shared"}),
        );
    };
    let a = {
        let d = tempfile::tempdir().unwrap();
        let lib = Library::open_with_vocabulary(d.path().join("library.db"), false).unwrap();
        Computer { _dir: d, lib }
    };
    join(&a);
    let rid = a.import("@article{rclone_paper,title={Through rclone},doi={10.7/rclone}}");
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "Through rclone");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    a.note(&rid, "Written on A");
    let status = a.call("sync_start", json!({"mode":"new"}));
    assert_eq!(status["where"], "shared → Omabib");
    assert!(remote_dir.join("Omabib/library.json").is_file());
    assert!(
        remote_dir
            .join("Omabib")
            .join(blob_path("rclone_paper", &pdf))
            .is_file()
    );
    let b = {
        let d = tempfile::tempdir().unwrap();
        let lib = Library::open_with_vocabulary(d.path().join("library.db"), false).unwrap();
        Computer { _dir: d, lib }
    };
    join(&b);
    assert_eq!(b.call("sync_inspect", json!({}))["counts"]["references"], 1);
    b.call("sync_start", json!({"mode":"join"}));
    assert_same(&a, &b);
    assert_eq!(
        b.call("get_pdf", json!({"ref_id":rid,"download":false}))["source"],
        "cloud"
    );
    b.note(&rid, "Written on B");
    settle(&[&a, &b]);
    assert_same(&a, &b);
    assert_eq!(a.count("SELECT count(*) FROM notes"), 2);
    // A connection that isn't in the config is refused with its name.
    let err = b
        .lib
        .call(
            "sync_connect",
            &json!({"provider":"rclone","remote":"nowhere"}),
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("nowhere"), "{err:#}");
}

fn export(c: &Computer, id: &str) -> String {
    c.call("export_bibtex", json!({"ids": [id]}))["bibtex"]
        .as_str()
        .unwrap()
        .to_string()
}

fn edit(c: &Computer, id: &str, bibtex: &str) {
    let rev = c.call("get_reference", json!({"id": id}))["revision"].clone();
    c.call(
        "upsert_reference",
        json!({"id": id, "expected_revision": rev, "bibtex": bibtex}),
    );
}

/// The metadata editor saves the whole entry, so two computers editing the same
/// entry before syncing settle on the later save, all of it. The library columns
/// and the export agree everywhere.
#[test]
fn editor_edits_from_two_computers_settle_on_one_entry() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let id = a.import(
        "@article{k,title={Old title},author={Doe, J.},year={2020},journal={J},pages={1--10}}",
    );
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    // A fixes the title and the pages. B, not yet synced, fixes the year later.
    edit(
        &a,
        &id,
        "@article{k,title={New title from A},author={Doe, J.},year={2020},journal={J},pages={11--20}}",
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    edit(
        &b,
        &id,
        "@article{k,title={Old title},author={Doe, J.},year={2021},journal={J},pages={1--10}}",
    );
    settle(&[&a, &b]);
    for c in [&a, &b] {
        let r = c.call("get_reference", json!({"id": &id}));
        assert_eq!(r["title"], "Old title", "{r}");
        assert_eq!(r["year"], "2021", "{r}");
        assert_eq!(r["fields"]["pages"], "1\u{2013}10", "{r}");
        let exported = export(c, &id);
        assert!(exported.contains("title = {Old title}"), "{exported}");
        assert!(exported.contains("year = {2021}"), "{exported}");
        assert!(!exported.contains("New title from A"), "{exported}");
    }
    assert_same(&a, &b);
}

/// A change whose columns disagree with its entry (as a library hit by the old
/// column-by-column merge could send) follows the entry.
#[test]
fn a_change_whose_columns_disagree_with_its_entry_follows_the_entry() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let id = a.import(
        "@article{k,title={Old title},author={Doe, J.},year={2020},journal={J},pages={1--10}}",
    );
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));

    let mut ch = omabib::sync::apply::Change {
        kind: "ref".into(),
        key: id.clone(),
        device: "olddevice".into(),
        ..Default::default()
    };
    let hlc = "9999999999999.00000.olddevice";
    ch.fields
        .insert("title".into(), json!("Title from a column"));
    ch.fields.insert("year".into(), json!("1999"));
    ch.fields.insert(
        "fields".into(),
        json!({"title":"Title from a column","author":"Doe, J.","year":"1999","journal":"J"}),
    );
    ch.fields.insert(
        "bibtex".into(),
        json!("@article{k,\nauthor = {Doe, J.},\njournal = {J},\npages = {11--20},\ntitle = {Title from the entry},\nyear = {2021},\n}"),
    );
    ch.clocks = ch.fields.keys().map(|k| (k.clone(), hlc.into())).collect();
    let bytes = omabib::sync::format::write_batch("olddevice", 1, "now", &[ch]).unwrap();
    let root = shared.path().join("Omabib");
    std::fs::create_dir_all(root.join("changes/olddevice")).unwrap();
    std::fs::write(root.join("changes/olddevice/0000000001.jsonl.gz"), bytes).unwrap();
    std::fs::write(
        root.join("devices/olddevice.json"),
        format!(r#"{{"device":"olddevice","name":"old","seq":1,"hlc":"{hlc}"}}"#),
    )
    .unwrap();
    settle(&[&a, &b]);
    for c in [&a, &b] {
        let r = c.call("get_reference", json!({"id": &id}));
        assert_eq!(r["title"], "Title from the entry", "{r}");
        assert_eq!(r["year"], "2021", "{r}");
        assert_eq!(r["fields"]["pages"], "11\u{2013}20", "{r}");
        assert_eq!(r["fields"]["title"], "Title from the entry", "{r}");
        let exported = export(c, &id);
        assert!(exported.contains("Title from the entry"), "{exported}");
        assert!(!exported.contains("column"), "{exported}");
    }
    assert_same(&a, &b);
}

/// Sync copies the entry text as it is: protected braces, a braced corporate
/// author, the DOI's case, escapes, and a URL all survive a join and an edit
/// made on the other computer.
#[test]
fn entry_text_survives_sync_unchanged() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let id = a.import(
        "@article{k,title={{DNA} sequencing of {E. coli}},author={Doe, J. and {World Health Organization}},year={2020},journal={J \\& Sons},pages={1--10},doi={10.1000/ABC},url={https://example.org/a_b%20c}}",
    );
    let before = export(&a, &id);
    assert!(
        before.contains("{{DNA} sequencing of {E. coli}}"),
        "{before}"
    );
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    settle(&[&a, &b]);
    assert_eq!(export(&b, &id), before);
    let rb = b.call("get_reference", json!({"id": &id}));
    edit(
        &b,
        &id,
        &rb["bibtex"].as_str().unwrap().replace("2020", "2021"),
    );
    settle(&[&a, &b]);
    assert_eq!(export(&a, &id), before.replace("2020", "2021"));
    assert_same(&a, &b);
}

#[test]
fn idle_syncs_leave_the_manifest_alone() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    a.import("@article{one,title={One}}");
    a.call("sync_start", json!({"mode":"new"}));
    let device: String = read_connection(&a.lib.path)
        .unwrap()
        .query_row("SELECT value FROM sync_state WHERE key='device'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let manifest = shared.path().join(format!("Omabib/devices/{device}.json"));
    let first = std::fs::read(&manifest).unwrap();
    a.sync();
    a.sync();
    assert_eq!(
        std::fs::read(&manifest).unwrap(),
        first,
        "idle syncs rewrote it"
    );

    a.import("@article{two,title={Two}}");
    a.sync();
    let edited = std::fs::read(&manifest).unwrap();
    assert_ne!(edited, first, "a new batch must be announced");

    // An hour after the last write, the heartbeat rewrites it.
    rusqlite::Connection::open(&a.lib.path)
        .unwrap()
        .execute(
            "UPDATE sync_state SET value='2000-01-01T00:00:00.000Z' WHERE key='manifest_written'",
            [],
        )
        .unwrap();
    a.sync();
    assert_ne!(std::fs::read(&manifest).unwrap(), edited);
}

#[test]
fn setup_requires_confirmed_empty_storage() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let root = shared.path().join("Omabib");
    assert_eq!(a.call("sync_inspect", json!({}))["exists"], false);
    for entry in [
        "library.json",
        "devices/orphan.json",
        "snapshots/orphan.jsonl.gz",
    ] {
        let path = root.join(entry);
        if entry == "library.json" {
            std::fs::create_dir(&path).unwrap();
        } else {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"old").unwrap();
        }
        assert!(a.lib.call("sync_inspect", &json!({})).is_err());
        assert!(a.lib.call("sync_start", &json!({"mode":"new"})).is_err());
        assert_eq!(a.call("sync_status", json!({}))["configured"], false);
        assert_eq!(
            a.count("SELECT count(*) FROM sync_state WHERE key='device'"),
            0
        );
        if path.is_dir() {
            std::fs::remove_dir(path).unwrap();
        } else {
            std::fs::remove_file(path).unwrap();
        }
    }
    a.call("sync_start", json!({"mode":"new"}));
    let marker = std::fs::read(root.join("library.json")).unwrap();
    let b = Computer::new(shared.path());
    assert!(b.lib.call("sync_start", &json!({"mode":"new"})).is_err());
    assert_eq!(std::fs::read(root.join("library.json")).unwrap(), marker);
}

#[test]
fn missing_and_changed_pdfs_do_not_block_edits_or_publish_wrong_bytes() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{retry,title={Retry}}");
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "original");
    let blob = shared.path().join("Omabib").join(blob_path("retry", &pdf));
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    std::fs::remove_file(&pdf).unwrap();
    let status = a.call("sync_start", json!({"mode":"new"}));
    assert_eq!(status["pending"], 1);
    assert!(status["message"].as_str().unwrap().contains("missing"));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    one_page_pdf(&pdf, "modified");
    a.note(&rid, "still sent");
    assert_eq!(a.sync()["deferred"], 1);
    assert!(!blob.exists());
    b.sync();
    assert_eq!(b.count("SELECT count(*) FROM notes"), 1);
    one_page_pdf(&pdf, "original");
    assert_eq!(a.sync()["deferred"], 0);
    assert_eq!(std::fs::read(blob).unwrap(), std::fs::read(pdf).unwrap());
}

#[test]
fn stale_citekey_pdf_is_preserved_and_corrupt_download_is_discarded() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let root = shared.path().join("Omabib");
    std::fs::create_dir_all(root.join("pdfs")).unwrap();
    let stale = root.join("pdfs/reused.pdf");
    one_page_pdf(&stale, "old");
    let old = std::fs::read(&stale).unwrap();
    let rid = a.import("@article{reused,title={Reused}}");
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "new");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    a.call("sync_start", json!({"mode":"new"}));
    let blob = root.join(blob_path("reused", &pdf));
    assert_eq!(std::fs::read(stale).unwrap(), old);
    assert_eq!(std::fs::read(&blob).unwrap(), std::fs::read(&pdf).unwrap());
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    std::fs::write(&blob, old).unwrap();
    let args = json!({"ref_id":rid,"download":false});
    assert!(b.lib.call("get_pdf", &args).is_err());
    assert_eq!(
        std::fs::read_dir(b._dir.path().join("pdfs"))
            .unwrap()
            .count(),
        0
    );
    std::fs::copy(&pdf, blob).unwrap();
    let got = b.call("get_pdf", args);
    assert_eq!(
        std::fs::read(got["path"].as_str().unwrap()).unwrap(),
        std::fs::read(pdf).unwrap()
    );
}

#[test]
fn interrupted_first_upload_can_resume_after_the_paper_is_deleted() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{gone,title={Gone}}");
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "delete me");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    let root = shared.path().join("Omabib");
    let blocked = root.join("pdfs");
    std::fs::write(&blocked, b"blocked").unwrap();
    assert!(a.lib.call("sync_start", &json!({"mode":"new"})).is_err());
    assert_eq!(a.count("SELECT count(*) FROM sync_uploads"), 1);
    assert!(root.join("library.json").is_file());
    std::fs::remove_file(blocked).unwrap();
    a.delete_ref(&rid);
    a.import("@article{later,title={Later}}");
    a.sync();
    assert_eq!(a.count("SELECT count(*) FROM sync_uploads"), 0);
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    assert_same(&a, &b);
}

#[test]
fn foreign_device_is_ignored_but_legacy_manifests_still_work() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    a.call("sync_start", json!({"mode":"new"}));
    let root = shared.path().join("Omabib");
    let dir = root.join("devices");
    let manifest = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut local: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let marker: Value =
        serde_json::from_slice(&std::fs::read(root.join("library.json")).unwrap()).unwrap();
    assert_eq!(local["library_id"], marker["library_id"]);
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    a.import("@article{legacy,title={Legacy}}");
    a.sync();
    local = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    local.as_object_mut().unwrap().remove("library_id");
    std::fs::write(manifest, local.to_string()).unwrap();
    std::fs::write(
        dir.join("foreign.json"),
        br#"{"library_id":"another","seq":1}"#,
    )
    .unwrap();
    b.sync();
    assert_same(&a, &b);
}

#[test]
fn shared_blob_survives_deletion_of_the_queued_link() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "shared");
    for key in ["first", "second"] {
        let rid = a.import(&format!("@article{{{key},title={{{key}}}}}"));
        a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    }
    std::fs::remove_file(&pdf).unwrap();
    a.call("sync_start", json!({"mode":"new"}));
    let c = read_connection(&a.lib.path).unwrap();
    let (rid, blob): (String, String) = c
        .query_row(
            "SELECT a.ref_id,u.path FROM attachments a JOIN sync_uploads u ON u.key=a.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    a.delete_ref(&rid);
    one_page_pdf(&pdf, "shared");
    a.sync();
    assert_eq!(
        std::fs::read(shared.path().join("Omabib").join(blob)).unwrap(),
        std::fs::read(pdf).unwrap()
    );
    assert_eq!(a.count("SELECT count(*) FROM sync_uploads"), 0);
}

#[test]
fn deleting_an_unsent_clip_does_not_block_either_computer() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{clip,title={Clip}}");
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "clip");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    let clip = a.call("add_visual_note",
        json!({"ref_id":rid,"project_id":null,"body":"Temporary","provenance":"human","source_pdf":pdf,"page":1,
            "rect_pt":{"x":72,"y":80,"width":200,"height":40}}));
    let blocked = shared.path().join("Omabib/clips");
    std::fs::write(&blocked, b"blocked").unwrap();
    assert!(a.lib.call("sync_now", &json!({})).is_err());
    std::fs::remove_file(blocked).unwrap();
    a.call(
        "delete_note",
        json!({"id":clip["id"],"expected_revision":clip["revision"],
        "confirm_ref_id":rid,"idempotency_key":"delete-clip"}),
    );
    a.note(&rid, "Keep this note");
    a.sync();
    b.sync();
    assert_same(&a, &b);
    assert_eq!(a.count("SELECT count(*) FROM sync_uploads"), 0);
    assert_eq!(b.count("SELECT count(*) FROM notes"), 1);
}

#[test]
fn queued_legacy_name_is_upgraded_before_upload() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{legacy,title={Legacy}}");
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "new");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    std::fs::remove_file(&pdf).unwrap();
    a.call("sync_start", json!({"mode":"new"}));
    let c = read_connection(&a.lib.path).unwrap();
    c.execute_batch(
        "UPDATE sync_uploads SET path='pdfs/legacy.pdf';
      UPDATE sync_base SET data=json_set(data,'$.blob','pdfs/legacy.pdf') WHERE kind='attachment';",
    )
    .unwrap();
    let root = shared.path().join("Omabib");
    std::fs::create_dir_all(root.join("pdfs")).unwrap();
    one_page_pdf(&root.join("pdfs/legacy.pdf"), "old");
    one_page_pdf(&pdf, "new");
    a.sync();
    assert_eq!(
        std::fs::read(root.join(blob_path("legacy", &pdf))).unwrap(),
        std::fs::read(pdf).unwrap()
    );
    assert_eq!(a.count("SELECT count(*) FROM sync_uploads"), 0);
}

#[test]
fn merge_after_disconnect_keeps_edits_deletions_and_concurrent_note_versions() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{kept,title={Original}}");
    let gone = a.import("@article{gone,title={Delete this}}");
    let note = a.note(&rid, "Original note");
    let contested = a.note(&rid, "Original shared note");
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    b.edit_note(&note, "Saved before disconnect");
    b.call("sync_disconnect", json!({}));
    edit(&b, &rid, "@article{kept,title={Offline edit}}");
    b.delete_ref(&gone);
    b.edit_note(&contested, "Local version");
    std::thread::sleep(std::time::Duration::from_millis(10));
    a.edit_note(&contested, "Remote version");
    a.note(&rid, "Remote addition");
    a.sync();
    let status = b.call(
        "sync_connect",
        json!({"provider":"folder","path":shared.path()}),
    );
    assert_eq!(status["configured"], false);
    b.call("sync_start", json!({"mode":"merge"}));
    settle(&[&a, &b]);
    assert_same(&a, &b);
    assert_eq!(
        b.count("SELECT count(*) FROM refs WHERE title='Offline edit'"),
        1
    );
    assert_eq!(b.count("SELECT count(*) FROM refs"), 1);
    for body in [
        "Saved before disconnect",
        "Local version",
        "Remote version",
        "Remote addition",
    ] {
        assert_eq!(
            b.count(&format!("SELECT count(*) FROM notes WHERE body='{body}'")),
            1,
            "{body}"
        );
    }
    assert_eq!(
        b.count("SELECT count(*) FROM sync_conflicts WHERE kind='note_copy'"),
        1
    );
}

#[test]
fn deleting_the_last_reference_offline_requires_an_explicit_choice() {
    for mode in ["merge", "replace"] {
        let shared = tempfile::tempdir().unwrap();
        let a = Computer::new(shared.path());
        let rid = a.import("@article{last,title={Last paper}}");
        a.call("sync_start", json!({"mode":"new"}));
        let mut b = Computer::new(shared.path());
        b.call("sync_start", json!({"mode":"join"}));
        b.call("sync_disconnect", json!({}));
        b.delete_ref(&rid);
        let path = b.lib.path.clone();
        drop(b.lib);
        b.lib = Library::open_with_vocabulary(path, false).unwrap();
        b.call(
            "sync_connect",
            json!({"provider":"folder","path":shared.path()}),
        );
        assert_eq!(b.call("sync_inspect", json!({}))["can_resume"], true);
        assert!(b.lib.call("sync_now", &json!({})).is_err());
        assert!(b.lib.call("sync_start", &json!({"mode":"join"})).is_err());
        a.sync();
        assert_eq!(a.count("SELECT count(*) FROM refs"), 1);
        b.call("sync_start", json!({"mode":mode}));
        settle(&[&a, &b]);
        assert_same(&a, &b);
        assert_eq!(
            a.count("SELECT count(*) FROM refs"),
            i64::from(mode == "replace")
        );
        assert_eq!(
            std::fs::read_dir(b._dir.path().join("backups"))
                .unwrap()
                .count(),
            1
        );
    }
}

#[test]
fn merge_into_another_library_does_not_resume_the_previous_device() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let a = Computer::new(first.path());
    a.import("@article{first,title={First}}");
    a.call("sync_start", json!({"mode":"new"}));
    a.call("sync_disconnect", json!({}));
    let b = Computer::new(second.path());
    b.import("@article{second,title={Second}}");
    b.call("sync_start", json!({"mode":"new"}));
    a.call(
        "sync_connect",
        json!({"provider":"folder","path":second.path()}),
    );
    assert_eq!(a.call("sync_inspect", json!({}))["can_resume"], false);
    a.call("sync_start", json!({"mode":"merge"}));
    settle(&[&a, &b]);
    assert_same(&a, &b);
    assert_eq!(b.count("SELECT count(*) FROM refs"), 2);
    assert_eq!(
        a.count("SELECT count(*) FROM sync_state WHERE key='paused_library'"),
        0
    );
}

#[test]
fn newer_highlight_alone_can_restore_a_deleted_paper_and_its_links() {
    use omabib::highlights;
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{lost,title={Lost paper}}");
    let project = a.call("create_project", json!({"name":"Reading"}))["id"].clone();
    a.call(
        "associate",
        json!({"ref_id":rid,"project_id":project,"labels":["core"]}),
    );
    let pdf = a._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "annotation");
    let aid = a.call("add_pdf", json!({"ref_id":rid,"path":pdf}))["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let clip = a.call(
        "add_visual_note",
        json!({"ref_id":rid,"project_id":project,"body":"Figure","provenance":"human",
            "source_pdf":pdf,"page":1,"rect_pt":{"x":72,"y":80,"width":200,"height":40}}),
    );
    let original: Vec<u8> = read_connection(&a.lib.path)
        .unwrap()
        .query_row("SELECT data FROM note_images", [], |r| r.get(0))
        .unwrap();
    let highlight = highlights::create(
        &a.lib,
        &rid,
        &aid,
        1,
        &[[72., 680., 240., 710.]],
        "annotation",
    )
    .unwrap();
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    b.delete_ref(&rid);
    b.sync();
    std::thread::sleep(std::time::Duration::from_millis(10));
    highlights::update(
        &a.lib,
        highlight["id"].as_str().unwrap(),
        Some("green"),
        Some("Keep me"),
    )
    .unwrap();
    a.sync();
    let conflicts = a.call("sync_conflicts", json!({}))["conflicts"].clone();
    assert_eq!(conflicts.as_array().unwrap().len(), 1, "{conflicts}");
    assert_eq!(a.count("SELECT count(*) FROM refs"), 0);
    let args = json!({"id":conflicts[0]["id"],"action":"restore"});
    // A write failure late in Restore must leave the saved copy intact.
    let c = read_connection(&a.lib.path).unwrap();
    c.execute_batch("CREATE TRIGGER fail_clip BEFORE INSERT ON note_images BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
    assert!(a.lib.call("sync_resolve", &args).is_err());
    assert_eq!(a.count("SELECT count(*) FROM refs"), 0);
    assert_eq!(a.count("SELECT count(*) FROM sync_conflict_clips"), 1);
    c.execute_batch("DROP TRIGGER fail_clip").unwrap();
    let restored = a.call("sync_resolve", args.clone())["ref_id"].clone();
    assert_eq!(a.count("SELECT count(*) FROM sync_conflict_clips"), 0);
    assert_ne!(restored, rid);
    assert!(a.lib.call("sync_resolve", &args).is_err());
    settle(&[&a, &b]);
    assert_same(&a, &b);
    for computer in [&a, &b] {
        let c = read_connection(&computer.lib.path).unwrap();
        let (hid,new_aid): (String,String) = c.query_row(
            "SELECT h.id,a.id FROM highlights h JOIN attachments a ON h.attachment_id=a.id AND h.ref_id=a.ref_id
             WHERE h.ref_id=? AND h.source_sha256=a.fingerprint AND h.color='green' AND h.comment='Keep me' AND h.quote='annotation'",
             [restored.as_str().unwrap()],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_ne!(highlight["id"], hid);
        assert_ne!(new_aid, aid);
        assert_eq!(
            computer.count("SELECT count(*) FROM associations WHERE labels='[\"core\"]'"),
            1
        );
        let (nid, bytes): (String, Vec<u8>) = c
            .query_row(
                "SELECT note_id,data FROM note_images JOIN notes ON notes.id=note_id
             WHERE project_id=? AND body='Figure'",
                [project.as_str().unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_ne!(clip["id"], nid);
        assert_eq!(bytes, original);
        let got = computer.call("get_pdf", json!({"ref_id":restored,"download":false}));
        assert_eq!(
            std::fs::read(got["path"].as_str().unwrap()).unwrap(),
            std::fs::read(&pdf).unwrap()
        );
    }
    let local = a.call("get_pdf", json!({"ref_id":restored,"download":false}));
    assert_eq!(local["path"], pdf.to_str().unwrap());
}

#[test]
fn project_change_preserves_an_undownloaded_legacy_pdf() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{legacy,title={A shared paper}}");
    let pdf = a._dir.path().join("legacy.pdf");
    one_page_pdf(&pdf, "legacy");
    a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    // Simulate a library with the original citekey-only file layout.
    let root = shared.path().join("Omabib");
    std::fs::rename(
        root.join(blob_path("legacy", &pdf)),
        root.join("pdfs/legacy.pdf"),
    )
    .unwrap();
    read_connection(&b.lib.path).unwrap().execute_batch(
        "UPDATE sync_base SET data=json_set(data,'$.blob','pdfs/legacy.pdf') WHERE kind='attachment';"
    ).unwrap();
    a.delete_ref(&rid);
    a.sync();
    std::thread::sleep(std::time::Duration::from_millis(10));
    let project = b.call("create_project", json!({"name":"Offline"}))["id"].clone();
    b.call(
        "associate",
        json!({"ref_id":rid,"project_id":project,"labels":["read"]}),
    );
    b.sync();
    let id = b.call("sync_conflicts", json!({}))["conflicts"][0]["id"].clone();
    let restored = b.call("sync_resolve", json!({"id":id,"action":"restore"}))["ref_id"].clone();
    settle(&[&a, &b]);
    assert_same(&a, &b);
    assert_eq!(b.count("SELECT count(*) FROM sync_uploads"), 0);
    for computer in [&a, &b] {
        let got = computer.call("get_pdf", json!({"ref_id":restored,"download":false}));
        assert_eq!(
            std::fs::read(got["path"].as_str().unwrap()).unwrap(),
            std::fs::read(&pdf).unwrap()
        );
    }
}

#[test]
fn adding_only_a_pdf_after_remote_deletion_allows_restore() {
    let shared = tempfile::tempdir().unwrap();
    let a = Computer::new(shared.path());
    let rid = a.import("@article{attachment,title={Paper}}");
    a.call("sync_start", json!({"mode":"new"}));
    let b = Computer::new(shared.path());
    b.call("sync_start", json!({"mode":"join"}));
    a.delete_ref(&rid);
    a.sync();
    std::thread::sleep(std::time::Duration::from_millis(10));
    let pdf = b._dir.path().join("paper.pdf");
    one_page_pdf(&pdf, "late attachment");
    b.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    b.sync();
    let id = b.call("sync_conflicts", json!({}))["conflicts"][0]["id"].clone();
    let restored = b.call("sync_resolve", json!({"id":id,"action":"restore"}))["ref_id"].clone();
    settle(&[&a, &b]);
    assert_same(&a, &b);
    let got = a.call("get_pdf", json!({"ref_id":restored,"download":false}));
    assert_eq!(
        std::fs::read(got["path"].as_str().unwrap()).unwrap(),
        std::fs::read(pdf).unwrap()
    );
}

#[test]
fn visual_note_conflict_keeps_the_clip_until_restore_or_dismissal() {
    for action in ["restore", "dismiss"] {
        let shared = tempfile::tempdir().unwrap();
        let a = Computer::new(shared.path());
        let rid = a.import("@article{figure,title={Figure}}");
        let pdf = a._dir.path().join("paper.pdf");
        one_page_pdf(&pdf, "plot");
        a.call("add_pdf", json!({"ref_id":rid,"path":pdf}));
        let clip = a.call(
            "add_visual_note",
            json!({"ref_id":rid,"project_id":null,"body":"Plot","provenance":"human",
                "source_pdf":pdf,"page":1,"rect_pt":{"x":72,"y":80,"width":200,"height":40}}),
        );
        a.call("sync_start", json!({"mode":"new"}));
        let b = Computer::new(shared.path());
        b.call("sync_start", json!({"mode":"join"}));
        let id = clip["id"].as_str().unwrap();
        let preview = b.call("delete_note_preview", json!({"id":id}));
        b.call(
            "delete_note",
            json!({"id":id,"expected_revision":preview["revision"],
            "confirm_ref_id":rid,"idempotency_key":"delete-plot"}),
        );
        b.sync();
        std::thread::sleep(std::time::Duration::from_millis(10));
        a.edit_note(id, "Updated plot");
        a.sync();
        let conflict = a.call("sync_conflicts", json!({}))["conflicts"][0]["id"].clone();
        assert_eq!(a.count("SELECT count(*) FROM sync_conflict_clips"), 1);
        a.call("sync_resolve", json!({"id":conflict,"action":action}));
        assert_eq!(a.count("SELECT count(*) FROM sync_conflict_clips"), 0);
        settle(&[&a, &b]);
        assert_same(&a, &b);
        assert_eq!(a.count("SELECT count(*) FROM refs"), 1);
        assert_eq!(b.count("SELECT count(*) FROM note_images JOIN notes ON id=note_id WHERE body='Updated plot'"),i64::from(action=="restore"));
    }
}
