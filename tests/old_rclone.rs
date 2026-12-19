//! Sync through an rclone older than 1.66, which rejects `--no-update-dir-modtime`.
//! A stand-in rclone reports 1.60.1, fails on that flag like the real one, and
//! passes everything else to the installed rclone. It runs without the test
//! harness (see Cargo.toml), so nothing else reads the environment it sets.
use omabib::db::Library;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

/// A path inside a single-quoted shell word.
fn shell_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

fn main() {
    let Some(real) = omabib::sync::store::rclone_binary() else {
        eprintln!("rclone not installed; skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("rclone");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n\
             if [ -f \"$0.busy\" ]; then echo '429 rate limit' >&2; exit 5; fi\n\
             for a in \"$@\"; do\n  \
               if [ \"$a\" = --no-update-dir-modtime ]; then echo 'Fatal error: unknown flag: --no-update-dir-modtime' >&2; exit 1; fi\n\
             done\n\
             if [ \"$1\" = version ]; then echo 'rclone v1.60.1'; exit 0; fi\n\
             exec {} \"$@\"\n",
            shell_quote(&real)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cloud = dir.path().join("cloud");
    std::fs::create_dir_all(&cloud).unwrap();
    let config = dir.path().join("rclone.conf");
    std::fs::write(
        &config,
        format!("[shared]\ntype = alias\nremote = {}\n", cloud.display()),
    )
    .unwrap();
    // No other thread runs yet, so setting the environment is sound.
    unsafe {
        std::env::set_var("OMABIB_RCLONE_BIN", &fake);
        std::env::set_var("OMABIB_RCLONE_CONFIG", &config);
    }
    let lib = Library::open_with_vocabulary(dir.path().join("library.db"), false).unwrap();
    let call = |method: &str, a: serde_json::Value| {
        lib.call(method, &a)
            .unwrap_or_else(|e| panic!("{method}: {e:#}"))
    };
    let rid = call(
        "import_bibtex",
        json!({"bibtex":"@article{old_rclone,title={Old rclone},doi={10.7/old}}"}),
    )["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let pdf = dir.path().join("paper.pdf");
    std::fs::write(&pdf, b"%PDF-1.4\n%%EOF\n").unwrap();
    call("add_pdf", json!({"ref_id":rid,"path":pdf}));
    call(
        "sync_connect",
        json!({"provider":"rclone","remote":"shared"}),
    );
    // A transient rclone error must never look like an empty remote.
    let busy = fake.with_extension("busy");
    std::fs::write(&busy, b"").unwrap();
    for method in ["sync_inspect", "sync_start"] {
        let err = lib.call(method, &json!({"mode":"new"})).unwrap_err();
        assert!(err.to_string().contains("429"), "{err:#}");
    }
    assert_eq!(call("sync_status", json!({}))["configured"], false);
    std::fs::remove_file(busy).unwrap();
    call("sync_start", json!({"mode":"new"}));
    assert!(cloud.join("Omabib/library.json").is_file());
    use sha2::{Digest, Sha256};
    let sha = Sha256::digest(std::fs::read(pdf).unwrap());
    assert!(
        cloud
            .join(format!("Omabib/pdfs/old_rclone-{sha:x}.pdf"))
            .is_file()
    );
}
