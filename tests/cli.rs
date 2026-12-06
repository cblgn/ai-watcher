//! Tests de bout en bout du binaire.

use std::path::Path;
use std::process::{Command, Output};

fn observatory(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_observatory"))
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_remove("RUST_LOG")
        .output()
        .expect("lancement du binaire")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn validate_accepts_the_repository_config() {
    let output = observatory(&["sources", "validate"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert!(stdout(&output).contains("0 erreur(s)"));
}

#[test]
fn validate_exits_with_code_2_on_invalid_config() {
    let output = observatory(&[
        "--config-dir",
        "tests/fixtures/config-invalid",
        "sources",
        "validate",
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stdout(&output).contains("[erreur] sources[dup].id"));
}

#[test]
fn other_commands_refuse_an_invalid_config() {
    let output = observatory(&[
        "--config-dir",
        "tests/fixtures/config-invalid",
        "sources",
        "list",
    ]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn migrate_export_import_and_stats() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("observatory.db");
    let restored = tmp.path().join("restored.db");
    let data = tmp.path().join("data");
    let (db, restored, data) = (path(&db), path(&restored), path(&data));

    assert!(observatory(&["--db", db, "db", "migrate"]).status.success());

    let export = observatory(&["--db", db, "db", "export", "--dir", data]);
    assert!(
        export.status.success(),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    assert!(Path::new(data).join("meta.json").is_file());
    assert!(Path::new(data).join("sources.jsonl").is_file());

    let import = observatory(&["--db", restored, "db", "import", "--dir", data]);
    assert!(
        import.status.success(),
        "{}",
        String::from_utf8_lossy(&import.stderr)
    );

    let stats = observatory(&["--db", restored, "stats"]);
    assert!(stats.status.success());
    let text = stdout(&stats);
    let config =
        observatory::config::Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config"))
            .expect("configuration du dépôt");
    let expected_active = config.sources.iter().filter(|s| s.enabled).count();
    let expected_line = format!("Sources : {expected_active} active(s), 0 retirée(s)");
    assert!(text.contains(&expected_line), "{text}");
    assert!(text.contains("Dernière collecte : aucune"), "{text}");
}

fn path(p: &Path) -> &str {
    p.to_str().expect("chemin UTF-8")
}
