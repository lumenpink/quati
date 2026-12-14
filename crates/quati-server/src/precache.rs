//! Precache progressivo da sessão (#17): distribui a mídia da aula aos
//! aparelhos dos estudantes **antes** das perguntas, com jitter por cliente e
//! limite de taxa no servidor, para eliminar o burst sincronizado de vídeo
//! quando a docente libera uma questão. Na hora do jogo, a mídia toca do
//! cache local do aparelho e o tráfego ao vivo volta a ser só mensagens curtas.
//!
//! Desde o #19, assets grandes são listados no manifesto como segmentos
//! lógicos (faixas via Range, com sha-256 próprio) e o cliente cacheia
//! segmento a segmento: recarregar a página no meio de um download perde no
//! máximo o segmento em andamento, nunca o asset inteiro.

use crate::auth::{AuthUser, DocenteUser};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Json, Response};
use bytes::Bytes;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::HashMap;
use std::path::{Component, Path as StdPath};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Tamanho de cada fatia servida (e unidade de pacing do limite de taxa).
const CHUNK_BYTES: u64 = 32 * 1024;

const MEDIA_EXTS: &[&str] = &[
    "mp4", "webm", "mov", "m4v", "mp3", "ogg", "oga", "wav", "m4a", "png", "jpg", "jpeg", "webp",
    "gif", "svg", "avif",
];

/// Configuração global do precache (ambiente, com padrões de sala de aula).
#[derive(Debug, Clone)]
pub struct PrecacheConfig {
    /// Limiar padrão de prontidão da turma (%), configurável por sessão.
    pub limiar_padrao_percent: u8,
    /// Limite de taxa de download de mídia por cliente, em KiB/s (0 = sem limite).
    pub taxa_kbps: u64,
    /// Janela máxima do jitter inicial por cliente, em ms.
    pub jitter_max_ms: u64,
    /// Tamanho de cada segmento do manifesto segmentado (#19), em bytes.
    pub segmento_bytes: u64,
    /// Assets maiores que isto (bytes) são listados por segmentos (#19);
    /// menores continuam como item único no manifesto.
    pub segmentar_acima_bytes: u64,
}

impl PrecacheConfig {
    pub fn from_env() -> Self {
        fn env_u64(nome: &str, padrao: u64) -> u64 {
            std::env::var(nome)
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(padrao)
        }
        Self {
            limiar_padrao_percent: env_u64("QUATI_PRECACHE_LIMIAR", 90).min(100) as u8,
            taxa_kbps: env_u64("QUATI_PRECACHE_TAXA_KBPS", 512),
            jitter_max_ms: env_u64("QUATI_PRECACHE_JITTER_MS", 4_000),
            segmento_bytes: env_u64("QUATI_PRECACHE_SEGMENTO_BYTES", 512 * 1024).max(1024),
            segmentar_acima_bytes: env_u64("QUATI_PRECACHE_SEGMENTAR_ACIMA_BYTES", 1024 * 1024),
        }
    }
}

/// Um segmento lógico de um asset grande (#19): uma faixa de bytes do
/// arquivo original, baixável via Range e com sha-256 próprio. A segmentação
/// é só uma visão sobre o arquivo existente — nada é duplicado no servidor.
#[derive(Debug, Clone, Serialize)]
pub struct SegmentoManifesto {
    /// Posição do segmento dentro do asset (0, 1, 2, ...).
    pub indice: usize,
    /// Primeiro byte do segmento (inclusive).
    pub inicio: u64,
    /// Último byte do segmento (inclusive).
    pub fim: u64,
    pub bytes: u64,
    pub sha256: String,
}

/// Um asset de mídia no manifesto da sessão.
#[derive(Debug, Clone, Serialize)]
pub struct AssetManifesto {
    /// Caminho relativo ao roteiro no acervo (ex.: `ativos/clip.mp4`).
    pub path: String,
    /// URL pública servida por `/acervo` (com Range e limite de taxa).
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    /// `video`, `audio` ou `imagem`.
    pub tipo: String,
    /// Mídia pesada (vídeo/áudio): é o que a versão leve omite.
    pub pesado: bool,
    /// Segmentos lógicos (#19), presentes só em assets acima do limiar de
    /// segmentação. O cliente baixa/confere/cacheia segmento a segmento e
    /// retoma entre recarregamentos do primeiro segmento faltante.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub segmentos: Vec<SegmentoManifesto>,
}

impl AssetManifesto {
    /// Unidades de progresso deste asset: 1 se inteiro, senão nº de segmentos.
    pub fn unidades(&self) -> usize {
        if self.segmentos.is_empty() {
            1
        } else {
            self.segmentos.len()
        }
    }
}

/// Fatia `conteudo` em segmentos de até `segmento_bytes`, cada um com seu
/// sha-256. Retorna vazio quando o asset não passa do limiar de segmentação.
pub fn fatiar_segmentos(
    conteudo: &[u8],
    segmento_bytes: u64,
    segmentar_acima_bytes: u64,
) -> Vec<SegmentoManifesto> {
    let total = conteudo.len() as u64;
    if segmento_bytes == 0 || total <= segmentar_acima_bytes {
        return Vec::new();
    }
    conteudo
        .chunks(segmento_bytes as usize)
        .enumerate()
        .map(|(i, fatia)| {
            let inicio = i as u64 * segmento_bytes;
            let mut hasher = Sha256::new();
            hasher.update(fatia);
            SegmentoManifesto {
                indice: i,
                inicio,
                fim: inicio + fatia.len() as u64 - 1,
                bytes: fatia.len() as u64,
                sha256: hex::encode(hasher.finalize()),
            }
        })
        .collect()
}

/// Manifesto calculado de uma sessão (cacheado no estado em memória).
#[derive(Debug, Clone, Serialize)]
pub struct ManifestoPrecache {
    pub gerado_em: String,
    pub total_bytes: u64,
    pub assets: Vec<AssetManifesto>,
}

impl ManifestoPrecache {
    /// Total de unidades de progresso da sessão (#19): assets inteiros contam
    /// 1; assets segmentados contam 1 por segmento. É o denominador do
    /// progresso/prontidão reportado pelos clientes.
    pub fn total_unidades(&self) -> usize {
        self.assets.iter().map(|a| a.unidades()).sum()
    }
}

/// Progresso reportado por um cliente, em unidades (#19): assets inteiros
/// valem 1 e assets segmentados valem 1 por segmento conferido.
#[derive(Debug, Clone, Default)]
pub struct ProgressoCliente {
    pub prontos: usize,
    pub total: usize,
}

/// Estado de precache de uma sessão ativa.
#[derive(Debug, Clone)]
pub struct SessaoPrecache {
    pub limiar_percent: u8,
    pub manifesto: Option<ManifestoPrecache>,
    pub progresso: HashMap<String, ProgressoCliente>,
}

impl SessaoPrecache {
    pub fn new(limiar_percent: u8) -> Self {
        Self {
            limiar_percent: limiar_percent.min(100),
            manifesto: None,
            progresso: HashMap::new(),
        }
    }
}

fn tipo_midia(ext: &str) -> (&'static str, bool) {
    match ext {
        "mp4" | "webm" | "mov" | "m4v" => ("video", true),
        "mp3" | "ogg" | "oga" | "wav" | "m4a" => ("audio", true),
        _ => ("imagem", false),
    }
}

/// Varre `acervo/<slug>/` e monta o manifesto com tamanho e sha-256 de cada
/// arquivo de mídia. Não duplica mídia: só indexa o que já está no disco.
/// Assets acima do limiar ganham a lista de segmentos lógicos (#19).
pub fn construir_manifesto(
    acervo_dir: &StdPath,
    roteiro_slug: &str,
    config: &PrecacheConfig,
) -> ManifestoPrecache {
    let base = acervo_dir.join(roteiro_slug);
    let mut assets = Vec::new();
    coletar_assets(&base, &base, roteiro_slug, config, &mut assets);
    assets.sort_by(|a, b| a.path.cmp(&b.path));
    let total_bytes = assets.iter().map(|a| a.bytes).sum();
    ManifestoPrecache {
        gerado_em: Utc::now().to_rfc3339(),
        total_bytes,
        assets,
    }
}

fn coletar_assets(
    base: &StdPath,
    dir: &StdPath,
    slug: &str,
    config: &PrecacheConfig,
    out: &mut Vec<AssetManifesto>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            coletar_assets(base, &path, slug, config, out);
        } else if path.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !MEDIA_EXTS.contains(&ext.as_str()) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let sha256 = hex::encode(hasher.finalize());
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let (tipo, pesado) = tipo_midia(&ext);
            let segmentos =
                fatiar_segmentos(&bytes, config.segmento_bytes, config.segmentar_acima_bytes);
            out.push(AssetManifesto {
                url: format!("/acervo/{slug}/{rel}"),
                bytes: bytes.len() as u64,
                sha256,
                path: rel,
                tipo: tipo.to_string(),
                pesado,
                segmentos,
            });
        }
    }
}

/// Retorna o manifesto da sessão, construindo e cacheando na primeira vez.
async fn manifesto_da_sessao(
    state: &AppState,
    sessao_id: &str,
    roteiro_slug: &str,
) -> ManifestoPrecache {
    {
        let map = state.precache.read().await;
        if let Some(entry) = map.get(sessao_id) {
            if let Some(m) = &entry.manifesto {
                return m.clone();
            }
        }
    }
    let acervo_dir = state.acervo_dir.clone();
    let slug = roteiro_slug.to_string();
    let config = state.precache_config.clone();
    let manifesto =
        tokio::task::spawn_blocking(move || construir_manifesto(&acervo_dir, &slug, &config))
            .await
            .unwrap_or_else(|_| ManifestoPrecache {
                gerado_em: Utc::now().to_rfc3339(),
                total_bytes: 0,
                assets: Vec::new(),
            });
    let mut map = state.precache.write().await;
    let entry = map
        .entry(sessao_id.to_string())
        .or_insert_with(|| SessaoPrecache::new(state.precache_config.limiar_padrao_percent));
    entry.manifesto = Some(manifesto.clone());
    manifesto
}

/// Fotografia da prontidão da turma para uma sessão (usada no painel docente,
/// no SSE `precache_progresso` e na resposta de `abrir_questao`).
pub async fn snapshot_prontidao(state: &AppState, sessao_id: &str) -> Value {
    let (limiar, progresso, total_assets) = {
        let map = state.precache.read().await;
        match map.get(sessao_id) {
            Some(entry) => (
                entry.limiar_percent,
                entry.progresso.clone(),
                entry
                    .manifesto
                    .as_ref()
                    .map(|m| m.total_unidades())
                    .unwrap_or(0),
            ),
            None => (
                state.precache_config.limiar_padrao_percent,
                HashMap::new(),
                0,
            ),
        }
    };

    let presentes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessao_presenca WHERE sessao_id = ?")
            .bind(sessao_id)
            .fetch_one(&state.pool)
            .await
            .unwrap_or(0);

    let total_clientes = (presentes as usize).max(progresso.len());
    let prontos_clientes = progresso
        .values()
        .filter(|p| p.total > 0 && p.prontos >= p.total)
        .count();
    let percent = (prontos_clientes * 100)
        .checked_div(total_clientes)
        .map(|p| p as u8)
        .unwrap_or(100);

    json!({
        "sessao_id": sessao_id,
        "prontos_clientes": prontos_clientes,
        "total_clientes": total_clientes,
        "percent": percent,
        "limiar_percent": limiar,
        "portao_liberado": percent >= limiar,
        "total_assets": total_assets,
        "clientes": progresso.iter().map(|(uid, p)| json!({
            "usuario_id": uid,
            "prontos": p.prontos,
            "total": p.total,
            "pronto": p.total > 0 && p.prontos >= p.total
        })).collect::<Vec<_>>()
    })
}

async fn fetch_sessao_precache(
    state: &AppState,
    sessao_id: &str,
) -> Result<(String, String), (StatusCode, Json<Value>)> {
    sqlx::query("SELECT turma_id, roteiro_slug FROM sessoes WHERE id = ?")
        .bind(sessao_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?
        .map(|r| {
            (
                r.get::<String, _>("turma_id"),
                r.get::<String, _>("roteiro_slug"),
            )
        })
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Sessão não encontrada" })),
            )
        })
}

async fn ensure_membro(
    state: &AppState,
    auth: &AuthUser,
    turma_id: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    if auth.papel == "docente" {
        return Ok(());
    }
    let found: Option<String> = sqlx::query_scalar(
        "SELECT usuario_id FROM turma_membros WHERE turma_id = ? AND usuario_id = ? AND deleted_at IS NULL",
    )
    .bind(turma_id)
    .bind(&auth.usuario_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(internal_err)?;
    if found.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "erro": "Estudante não pertence à turma desta sessão" })),
        ));
    }
    Ok(())
}

/// `GET /api/sessao/{id}/precache/manifesto` — Manifesto de mídia da sessão.
pub async fn manifesto_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (turma_id, roteiro_slug) = fetch_sessao_precache(&state, &sessao_id).await?;
    ensure_membro(&state, &auth, &turma_id).await?;

    let manifesto = manifesto_da_sessao(&state, &sessao_id, &roteiro_slug).await;
    let limiar = {
        let map = state.precache.read().await;
        map.get(&sessao_id)
            .map(|e| e.limiar_percent)
            .unwrap_or(state.precache_config.limiar_padrao_percent)
    };

    Ok(Json(json!({
        "sessao_id": sessao_id,
        "gerado_em": manifesto.gerado_em,
        "limiar_percent": limiar,
        "jitter_max_ms": state.precache_config.jitter_max_ms,
        "taxa_kbps": state.precache_config.taxa_kbps,
        "segmento_bytes": state.precache_config.segmento_bytes,
        "segmentar_acima_bytes": state.precache_config.segmentar_acima_bytes,
        "total_bytes": manifesto.total_bytes,
        "total_unidades": manifesto.total_unidades(),
        "assets": manifesto.assets
    })))
}

#[derive(Debug, Deserialize)]
pub struct ProgressoRequest {
    pub prontos: usize,
    pub total: usize,
}

/// `POST /api/sessao/{id}/precache/progresso` — Cliente reporta o próprio progresso.
pub async fn progresso_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
    Json(req): Json<ProgressoRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let (turma_id, _) = fetch_sessao_precache(&state, &sessao_id).await?;
    ensure_membro(&state, &auth, &turma_id).await?;

    {
        let mut map = state.precache.write().await;
        let entry = map
            .entry(sessao_id.clone())
            .or_insert_with(|| SessaoPrecache::new(state.precache_config.limiar_padrao_percent));
        entry.progresso.insert(
            auth.usuario_id.clone(),
            ProgressoCliente {
                prontos: req.prontos,
                total: req.total,
            },
        );
    }

    let snap = snapshot_prontidao(&state, &sessao_id).await;
    let publico = json!({
        "prontos_clientes": snap["prontos_clientes"],
        "total_clientes": snap["total_clientes"],
        "percent": snap["percent"]
    });
    let docente = json!({
        "prontos_clientes": snap["prontos_clientes"],
        "total_clientes": snap["total_clientes"],
        "percent": snap["percent"],
        "limiar_percent": snap["limiar_percent"],
        "portao_liberado": snap["portao_liberado"],
        "total_assets": snap["total_assets"]
    });
    state.publish_sse(&sessao_id, "precache_progresso", publico, Some(docente));

    Ok(Json(snap))
}

/// `GET /api/sessao/{id}/precache/prontidao` (Exclusivo docente) — Prontidão da turma.
pub async fn prontidao_handler(
    DocenteUser(_docente): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    fetch_sessao_precache(&state, &sessao_id).await?;
    Ok(Json(snapshot_prontidao(&state, &sessao_id).await))
}

fn content_type_de(path: &StdPath) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        _ => "application/octet-stream",
    }
}

enum FaixaRange {
    Completa,
    Parcial(u64, u64),
    Invalida,
}

/// Interpreta um cabeçalho `Range` de faixa única (`bytes=a-b`, `bytes=a-`, `bytes=-n`).
fn interpretar_range(hdr: Option<&str>, len: u64) -> FaixaRange {
    let Some(hdr) = hdr else {
        return FaixaRange::Completa;
    };
    let Some(spec) = hdr.trim().strip_prefix("bytes=") else {
        return FaixaRange::Invalida;
    };
    if spec.contains(',') {
        // Faixas múltiplas não são suportadas: entrega o arquivo inteiro.
        return FaixaRange::Completa;
    }
    let Some((ini, fim)) = spec.split_once('-') else {
        return FaixaRange::Invalida;
    };
    if ini.is_empty() {
        // Sufixo: últimos N bytes.
        let Ok(n) = fim.parse::<u64>() else {
            return FaixaRange::Invalida;
        };
        if n == 0 || len == 0 {
            return FaixaRange::Invalida;
        }
        let start = len.saturating_sub(n);
        return FaixaRange::Parcial(start, len - 1);
    }
    let Ok(start) = ini.parse::<u64>() else {
        return FaixaRange::Invalida;
    };
    if start >= len {
        return FaixaRange::Invalida;
    }
    if fim.is_empty() {
        return FaixaRange::Parcial(start, len - 1);
    }
    let Ok(end) = fim.parse::<u64>() else {
        return FaixaRange::Invalida;
    };
    if end < start {
        return FaixaRange::Invalida;
    }
    FaixaRange::Parcial(start, end.min(len - 1))
}

/// Reserva o instante de envio da próxima fatia deste cliente, espaçando as
/// fatias para respeitar `taxa_kbps` por cliente (anti-burst no servidor).
async fn aguardar_slot_taxa(state: &AppState, cliente: &str, bytes: u64) {
    let taxa_bytes = state.precache_config.taxa_kbps * 1024;
    if taxa_bytes == 0 {
        return;
    }
    let slot = {
        let mut map = state.taxa_slots.lock().await;
        map.entry(cliente.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(Instant::now())))
            .clone()
    };
    let inicio = {
        let mut guard = slot.lock().await;
        let agora = Instant::now();
        let ini = (*guard).max(agora);
        *guard = ini + Duration::from_secs_f64(bytes as f64 / taxa_bytes as f64);
        ini
    };
    tokio::time::sleep_until(inicio).await;
}

fn chave_cliente(headers: &HeaderMap) -> String {
    if let Some(v) = headers.get("x-quati-cliente").and_then(|v| v.to_str().ok()) {
        let limpo: String = v
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(64)
            .collect();
        if !limpo.is_empty() {
            return limpo;
        }
    }
    if let Some(cookie) = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
    {
        for parte in cookie.split(';') {
            if let Some(token) = parte.trim().strip_prefix("quati_session=") {
                let mut hasher = Sha256::new();
                hasher.update(token.as_bytes());
                return format!("sess-{}", &hex::encode(hasher.finalize())[..16]);
            }
        }
    }
    "anon".to_string()
}

/// `GET /acervo/{*path}` — Entrega de mídia do acervo com suporte a Range
/// (retomada do precache) e limite de taxa por cliente. Substitui o `ServeDir`
/// anterior mantendo o mesmo contrato de URL e de Range do #10.
pub async fn acervo_file_handler(
    Path(rel_path): Path<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let rel = StdPath::new(&rel_path);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return erro_json(StatusCode::BAD_REQUEST, "Caminho inválido");
    }

    let full = state.acervo_dir.join(rel);
    let Ok(meta) = tokio::fs::metadata(&full).await else {
        return erro_json(StatusCode::NOT_FOUND, "Arquivo não encontrado no acervo");
    };
    if !meta.is_file() {
        return erro_json(StatusCode::NOT_FOUND, "Arquivo não encontrado no acervo");
    }
    let len = meta.len();

    let range_hdr = headers.get(RANGE).and_then(|v| v.to_str().ok());
    let (status, start, end) = match interpretar_range(range_hdr, len) {
        FaixaRange::Completa => (StatusCode::OK, 0, len.saturating_sub(1)),
        FaixaRange::Parcial(s, e) => (StatusCode::PARTIAL_CONTENT, s, e),
        FaixaRange::Invalida => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())
                .unwrap_or_else(|_| erro_json(StatusCode::INTERNAL_SERVER_ERROR, "erro"));
        }
    };
    let total = if len == 0 { 0 } else { end - start + 1 };

    let Ok(mut arquivo) = tokio::fs::File::open(&full).await else {
        return erro_json(StatusCode::NOT_FOUND, "Arquivo não encontrado no acervo");
    };
    if start > 0 && arquivo.seek(SeekFrom::Start(start)).await.is_err() {
        return erro_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Falha ao posicionar no arquivo",
        );
    }

    let cliente = chave_cliente(&headers);
    let stream = futures_util::stream::unfold(
        (arquivo, total, state.clone(), cliente),
        |(mut arq, restante, st, cl)| async move {
            if restante == 0 {
                return None;
            }
            let n = restante.min(CHUNK_BYTES);
            aguardar_slot_taxa(&st, &cl, n).await;
            let mut buf = vec![0u8; n as usize];
            match arq.read_exact(&mut buf).await {
                Ok(_) => Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                    (arq, restante - n, st, cl),
                )),
                Err(e) => Some((Err(e), (arq, 0, st, cl))),
            }
        },
    );

    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, content_type_de(&full))
        .header(CONTENT_LENGTH, total)
        .header(ACCEPT_RANGES, "bytes");
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| erro_json(StatusCode::INTERNAL_SERVER_ERROR, "erro"))
}

fn erro_json(status: StatusCode, msg: &str) -> Response {
    axum::response::IntoResponse::into_response((status, Json(json!({ "erro": msg }))))
}

fn internal_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_completa_sem_cabecalho() {
        assert!(matches!(interpretar_range(None, 100), FaixaRange::Completa));
    }

    #[test]
    fn range_parcial_e_sufixo() {
        match interpretar_range(Some("bytes=0-4"), 16) {
            FaixaRange::Parcial(s, e) => assert_eq!((s, e), (0, 4)),
            _ => panic!("esperava parcial"),
        }
        match interpretar_range(Some("bytes=5-"), 16) {
            FaixaRange::Parcial(s, e) => assert_eq!((s, e), (5, 15)),
            _ => panic!("esperava parcial"),
        }
        match interpretar_range(Some("bytes=-4"), 16) {
            FaixaRange::Parcial(s, e) => assert_eq!((s, e), (12, 15)),
            _ => panic!("esperava parcial"),
        }
    }

    #[test]
    fn range_invalida() {
        assert!(matches!(
            interpretar_range(Some("bytes=99-100"), 16),
            FaixaRange::Invalida
        ));
        assert!(matches!(
            interpretar_range(Some("items=0-4"), 16),
            FaixaRange::Invalida
        ));
    }

    #[test]
    fn manifesto_classifica_midia_pesada() {
        let base = std::env::temp_dir().join(format!("quati_pc_unit_{}", std::process::id()));
        let slug_dir = base.join("aula-01/ativos");
        std::fs::create_dir_all(&slug_dir).unwrap();
        std::fs::write(slug_dir.join("clip.mp4"), b"video-falso").unwrap();
        std::fs::write(slug_dir.join("foto.webp"), b"img").unwrap();
        std::fs::write(base.join("aula-01/roteiro.toml"), b"titulo='x'").unwrap();

        let m = construir_manifesto(&base, "aula-01", &PrecacheConfig::from_env());
        assert_eq!(m.assets.len(), 2);
        let video = m
            .assets
            .iter()
            .find(|a| a.path.ends_with("clip.mp4"))
            .unwrap();
        assert_eq!(video.tipo, "video");
        assert!(video.pesado);
        assert_eq!(video.bytes, 11);
        assert_eq!(video.sha256.len(), 64);
        let foto = m
            .assets
            .iter()
            .find(|a| a.path.ends_with("foto.webp"))
            .unwrap();
        assert!(!foto.pesado);
        assert_eq!(m.total_bytes, 14);
        // Assets pequenos não segmentam: 1 unidade de progresso cada.
        assert!(m.assets.iter().all(|a| a.segmentos.is_empty()));
        assert_eq!(m.total_unidades(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn segmentos_so_acima_do_limiar_e_hashes_conferem() {
        let conteudo: Vec<u8> = (0..2_500u32).map(|i| (i % 251) as u8).collect();
        // Abaixo (ou igual) ao limiar: sem segmentação.
        assert!(fatiar_segmentos(&conteudo, 1_000, 2_500).is_empty());
        assert!(fatiar_segmentos(&conteudo, 1_000, 4_096).is_empty());

        let segs = fatiar_segmentos(&conteudo, 1_000, 1_024);
        assert_eq!(segs.len(), 3);
        assert_eq!(
            (segs[0].inicio, segs[0].fim, segs[0].bytes),
            (0, 999, 1_000)
        );
        assert_eq!(
            (segs[1].inicio, segs[1].fim, segs[1].bytes),
            (1_000, 1_999, 1_000)
        );
        assert_eq!(
            (segs[2].inicio, segs[2].fim, segs[2].bytes),
            (2_000, 2_499, 500)
        );
        // Cada hash confere com a fatia correspondente do arquivo original.
        for s in &segs {
            let fatia = &conteudo[s.inicio as usize..=s.fim as usize];
            let mut h = Sha256::new();
            h.update(fatia);
            assert_eq!(s.sha256, hex::encode(h.finalize()));
        }
        // Segmentos remontam o arquivo inteiro, sem buracos nem sobreposição.
        let remontado: Vec<u8> = segs
            .iter()
            .flat_map(|s| conteudo[s.inicio as usize..=s.fim as usize].to_vec())
            .collect();
        assert_eq!(remontado, conteudo);
    }

    #[test]
    fn manifesto_segmenta_video_grande() {
        let base = std::env::temp_dir().join(format!("quati_pc_seg_{}", std::process::id()));
        let slug_dir = base.join("aula-02/ativos");
        std::fs::create_dir_all(&slug_dir).unwrap();
        let clip: Vec<u8> = (0..3_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(slug_dir.join("clip.mp4"), &clip).unwrap();
        std::fs::write(slug_dir.join("foto.webp"), b"img").unwrap();

        let mut config = PrecacheConfig::from_env();
        config.segmento_bytes = 1_000;
        config.segmentar_acima_bytes = 1_024;
        let m = construir_manifesto(&base, "aula-02", &config);
        let video = m
            .assets
            .iter()
            .find(|a| a.path.ends_with("clip.mp4"))
            .unwrap();
        assert_eq!(video.segmentos.len(), 3);
        assert_eq!(video.unidades(), 3);
        let foto = m
            .assets
            .iter()
            .find(|a| a.path.ends_with("foto.webp"))
            .unwrap();
        assert!(foto.segmentos.is_empty());
        assert_eq!(foto.unidades(), 1);
        assert_eq!(m.total_unidades(), 4);
        // O hash do asset completo continua sendo o do arquivo inteiro.
        let mut h = Sha256::new();
        h.update(&clip);
        assert_eq!(video.sha256, hex::encode(h.finalize()));
        let _ = std::fs::remove_dir_all(&base);
    }
}
