//! quati#31 / gost#87 — conformidade à versão canônica.
//!
//! Roda as suítes shell que provam o fail-fast de carimbo
//! (`tests/test-version-check.sh`) e a auditoria do workflow de bump
//! pós-merge (`tests/test-version-workflow.sh`) dentro do `cargo test`,
//! para a esteira hermética executar as duas sem passo extra.

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    // crates/quati-server -> raiz do workspace
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn run_suite(script: &str) {
    let root = repo_root();
    let path = root.join("tests").join(script);
    let output = Command::new("bash")
        .arg(&path)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|e| panic!("falha ao executar {}: {e}", path.display()));
    assert!(
        output.status.success(),
        "{} falhou:\nstdout:\n{}\nstderr:\n{}",
        script,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn carimbo_do_artefato_confere_com_o_version() {
    run_suite("test-version-check.sh");
}

#[test]
fn workflow_tem_bump_pos_merge_e_fail_fast() {
    run_suite("test-version-workflow.sh");
}
