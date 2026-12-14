//! #20 — Publicação do binário Android idempotente.
//!
//! Regressão do run 14: o passo Publish do workflow fazia PUT do pacote
//! genérico versionado sem remover o arquivo antes; o Forgejo rejeita
//! PUT sobre arquivo existente, então quando `VERSION` não avançou entre
//! dois pushes na main (run 10 e run 14, ambos `0.1.0-dev.12`) a
//! publicação falhou com exit 22 do curl e o binário novo nunca chegou
//! ao registro. Este teste fixa o contrato no próprio workflow: o DELETE
//! do arquivo versionado precisa existir e vir antes do PUT versionado
//! (mesmo padrão já usado para o `latest`).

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
fn publish_remove_versao_antes_do_put() {
    let workflow = workflow_ci();

    let put = pos_comando_versionado(&workflow, "-X PUT")
        .expect("o workflow deve publicar o pacote versionado com PUT");
    let delete = pos_comando_versionado(&workflow, "-X DELETE").expect(
        "o passo Publish deve remover o arquivo versionado antes do PUT \
         (o Forgejo rejeita PUT sobre arquivo de pacote genérico existente)",
    );

    assert!(
        delete < put,
        "o DELETE do pacote versionado deve vir antes do PUT no passo Publish"
    );
}
