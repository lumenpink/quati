//! #20 — Publicação do binário Android idempotente.
//!
//! Contrato original (#20): o passo Publish fazia PUT do pacote genérico
//! versionado removendo o arquivo antes, porque o Forgejo rejeita PUT
//! sobre arquivo existente e, quando o `VERSION` não avançava entre dois
//! pushes na main, a publicação falhava (run 14, `0.1.0-dev.12`).
//!
//! Contrato atual (#31, regra-mãe gost#87): o `VERSION` volta a andar a
//! cada merge (job `version-bump` pós-merge), e republicar conteúdo sob
//! a mesma versão é proibido — versão é identidade, não rótulo. O DELETE
//! versionado saiu do workflow: se a versão já existe no registro, o
//! passo de publicação falha com `ERR_VERSION_REPUBLISH` antes do PUT.
//! A "idempotência" do #20 vira fail-fast nomeado, não sobrescrita.

use std::path::PathBuf;

fn workflow_ci() -> String {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir
        .join("..")
        .join("..")
        .join(".forgejo")
        .join("workflows")
        .join("ci.yml");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("não foi possível ler {}: {e}", path.display()))
}

/// Posição do primeiro comando curl com o método dado cuja URL (nos
/// caracteres seguintes) é a do pacote versionado `${VERSION}`.
fn pos_comando_versionado(workflow: &str, metodo: &str) -> Option<usize> {
    let mut busca = 0;
    while let Some(rel) = workflow[busca..].find(metodo) {
        let ini = busca + rel;
        let fim = (ini + 400).min(workflow.len());
        if workflow[ini..fim].contains("${VERSION}") {
            return Some(ini);
        }
        busca = ini + metodo.len();
    }
    None
}

#[test]
fn publish_nao_remove_versao_antes_do_put() {
    let workflow = workflow_ci();

    assert!(
        pos_comando_versionado(&workflow, "-X PUT").is_some(),
        "o workflow deve publicar o pacote versionado com PUT"
    );
    assert!(
        pos_comando_versionado(&workflow, "-X DELETE").is_none(),
        "o passo Publish NÃO pode remover o arquivo versionado: \
         republicar sob a mesma versão é proibido (gost#87, quati#31)"
    );
}

#[test]
fn publish_falha_se_versao_ja_existe_no_registro() {
    let workflow = workflow_ci();

    let check = workflow
        .find("ERR_VERSION_REPUBLISH")
        .expect("o passo Publish deve falhar com ERR_VERSION_REPUBLISH se a versão já existir");
    let put = pos_comando_versionado(&workflow, "-X PUT")
        .expect("o workflow deve publicar o pacote versionado com PUT");

    assert!(
        check < put,
        "a conferência de existência (ERR_VERSION_REPUBLISH) deve vir antes do PUT versionado"
    );
}
