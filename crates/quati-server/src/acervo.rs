use crate::auth::DocenteUser;
use crate::precache::SessaoPrecache;
use crate::state::{ActiveSessionRuntime, AppState, EtapaCarregada};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Json;
use chrono::Utc;
use joaju_quiz::{
    parse_faixa, parse_question_markdown, parse_roteiro_toml, EtapaRoteiro, QuestionSpec,
};
use joaju_slides::{parse_markdown_deck, render_deck_html_fragments, render_markdown_fragment};
use quati_core::new_uuid_v7;
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path as StdPath};

#[derive(Debug, Deserialize)]
pub struct CriarSessaoRequest {
    pub turma_id: String,
    pub roteiro_slug: String,
    #[serde(default)]
    pub titulo: Option<String>,
    #[serde(default = "default_modo_participacao")]
    pub modo_participacao: String,
    #[serde(default = "default_formacao_grupos")]
    pub formacao_grupos: String,
    #[serde(default = "default_dinamica_grupo")]
    pub dinamica_grupo: String,
    #[serde(default = "default_max_por_grupo")]
    pub max_por_grupo: i64,
    /// Limiar de prontidão do precache (#17), em %; ausente usa o padrão do servidor.
    #[serde(default)]
    pub precache_limiar_percent: Option<u8>,
}

fn default_modo_participacao() -> String {
    "individual".to_string()
}
fn default_formacao_grupos() -> String {
    "manual".to_string()
}
fn default_dinamica_grupo() -> String {
    "resposta_unica".to_string()
}
fn default_max_por_grupo() -> i64 {
    4
}

/// Loads `acervo/<roteiro_slug>/roteiro.toml` and all referenced slides & questions from disk.
pub fn carregar_roteiro_do_disco(
    acervo_dir: &StdPath,
    roteiro_slug: &str,
) -> Result<ActiveSessionRuntime, String> {
    if roteiro_slug.is_empty()
        || roteiro_slug.contains("..")
        || StdPath::new(roteiro_slug)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Slug de roteiro inválido".to_string());
    }

    let base_dir = acervo_dir.join(roteiro_slug);
    let roteiro_raw = std::fs::read_to_string(base_dir.join("roteiro.toml"))
        .map_err(|e| format!("Falha ao ler roteiro.toml: {e}"))?;
    let roteiro =
        parse_roteiro_toml(&roteiro_raw).map_err(|e| format!("roteiro.toml inválido: {e}"))?;

    let mut etapas = Vec::with_capacity(roteiro.etapas.len());
    for etapa in &roteiro.etapas {
        match etapa {
            EtapaRoteiro::Slides { arquivo, faixa } => {
                let md_path = safe_join(&base_dir, arquivo)?;
                let md = std::fs::read_to_string(&md_path)
                    .map_err(|e| format!("Falha ao ler {arquivo}: {e}"))?;
                let deck =
                    parse_markdown_deck(&md).map_err(|e| format!("Slides inválidos: {e}"))?;
                let mut fragments = render_deck_html_fragments(&deck)
                    .map_err(|e| format!("Erro ao renderizar slides: {e}"))?;

                if let Some(f) = faixa {
                    let (start, end) = parse_faixa(f).map_err(|e| e.to_string())?;
                    fragments.retain(|s| s.slide_index >= start && s.slide_index <= end);
                }

                etapas.push(EtapaCarregada::Slides { slides: fragments });
            }
            EtapaRoteiro::Questao { arquivo } => {
                let q_path = safe_join(&base_dir, arquivo)?;
                let md = std::fs::read_to_string(&q_path)
                    .map_err(|e| format!("Falha ao ler {arquivo}: {e}"))?;
                let questao = parse_question_markdown(&md)
                    .map_err(|e| format!("Questão inválida ({arquivo}): {e}"))?;

                let enunciado_html = render_markdown_fragment(&questao.enunciado_md)
                    .map_err(|e| format!("Erro HTML enunciado: {e}"))?;
                let explicacao_html = questao
                    .explicacao_md
                    .as_deref()
                    .map(render_markdown_fragment)
                    .transpose()
                    .map_err(|e| format!("Erro HTML explicação: {e}"))?;

                let opcoes_raw: Vec<&str> = match &questao.spec {
                    QuestionSpec::MultiplaEscolha { alternativas }
                    | QuestionSpec::MultiplaSelecao { alternativas }
                    | QuestionSpec::Enquete { alternativas } => {
                        alternativas.iter().map(|a| a.texto.as_str()).collect()
                    }
                    QuestionSpec::Ordenacao { itens } => {
                        itens.iter().map(|i| i.texto.as_str()).collect()
                    }
                    _ => Vec::new(),
                };
                let mut opcoes_html = Vec::with_capacity(opcoes_raw.len());
                for txt in opcoes_raw {
                    let rendered = render_markdown_fragment(txt)
                        .map_err(|e| format!("Erro HTML alternativa: {e}"))?;
                    opcoes_html.push(rendered);
                }

                etapas.push(EtapaCarregada::Questao {
                    questao,
                    enunciado_html,
                    explicacao_html,
                    opcoes_html,
                });
            }
        }
    }

    let seed_sessao: u64 = rand::thread_rng().gen();
    Ok(ActiveSessionRuntime {
        roteiro,
        etapas,
        seed_sessao,
    })
}

fn safe_join(base: &StdPath, rel: &str) -> Result<std::path::PathBuf, String> {
    let p = StdPath::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!("Caminho inválido no roteiro: {rel}"));
    }
    Ok(base.join(p))
}

/// `POST /api/sessoes` (Exclusivo docente) — Creates a session in SQLite and loads its `acervo/` runtime.
pub async fn criar_sessao_handler(
    DocenteUser(_docente): DocenteUser,
    State(state): State<AppState>,
    Json(req): Json<CriarSessaoRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let turma_ok: Option<String> =
        sqlx::query_scalar("SELECT id FROM turmas WHERE id = ? AND deleted_at IS NULL")
            .bind(&req.turma_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "erro": e.to_string() })),
                )
            })?;

    if turma_ok.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Turma não encontrada" })),
        ));
    }

    let runtime = carregar_roteiro_do_disco(&state.acervo_dir, &req.roteiro_slug)
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "erro": e }))))?;

    let sessao_id = new_uuid_v7();
    let titulo = req.titulo.unwrap_or_else(|| runtime.roteiro.titulo.clone());
    let tempo_padrao = runtime.roteiro.tempo_segundos_padrao.unwrap_or(45) as i64;
    let total_etapas = runtime.etapas.len();
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        r#"
        INSERT INTO sessoes (
            id, turma_id, roteiro_slug, titulo, modo_participacao, formacao_grupos,
            max_por_grupo, dinamica_grupo, tempo_segundos_padrao, status, fase,
            origin_node, updated_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'aguardando', 'aguardando', 'local', ?)
        "#,
    )
    .bind(&sessao_id)
    .bind(&req.turma_id)
    .bind(&req.roteiro_slug)
    .bind(&titulo)
    .bind(&req.modo_participacao)
    .bind(&req.formacao_grupos)
    .bind(req.max_por_grupo)
    .bind(&req.dinamica_grupo)
    .bind(tempo_padrao)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erro": e.to_string() })),
        )
    })?;

    {
        let mut sessions = state.sessions.write().await;
        sessions.insert(sessao_id.clone(), runtime);
    }

    {
        let limiar = req
            .precache_limiar_percent
            .unwrap_or(state.precache_config.limiar_padrao_percent);
        let mut precache = state.precache.write().await;
        precache.insert(sessao_id.clone(), SessaoPrecache::new(limiar));
    }

    Ok(Json(json!({
        "sessao_id": sessao_id,
        "titulo": titulo,
        "total_etapas": total_etapas
    })))
}
