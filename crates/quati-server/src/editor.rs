use crate::auth::DocenteUser;
use crate::state::AppState;
use askama::Template;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json, Response};
use image::imageops::FilterType;
use image::ImageFormat;
use joaju_quiz::{parse_question_markdown, parse_roteiro_toml};
use joaju_slides::parse_markdown_deck;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Cursor;
use std::path::{Component, Path as StdPath};

#[derive(Template)]
#[template(path = "editor.html")]
struct EditorTemplate;

#[derive(Debug, Deserialize)]
pub struct ArquivoQuery {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct SalvarArquivoRequest {
    pub path: String,
    pub conteudo: String,
}

/// `GET /editor` (Exclusivo docente)
pub async fn editor_page_handler(DocenteUser(_doc): DocenteUser) -> Response {
    match EditorTemplate.render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "erro": e.to_string() })),
        )
            .into_response(),
    }
}

/// `GET /api/editor/roteiros` (Exclusivo docente)
pub async fn listar_roteiros_handler(
    DocenteUser(_doc): DocenteUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut roteiros = Vec::new();
    if state.acervo_dir.exists() {
        let entries = std::fs::read_dir(&state.acervo_dir).map_err(io_err)?;
        for entry in entries {
            let entry = entry.map_err(io_err)?;
            if entry.path().is_dir() {
                let slug = entry.file_name().to_string_lossy().to_string();
                let mut arquivos = Vec::new();
                collect_rel_files(&entry.path(), &entry.path(), &mut arquivos).map_err(io_err)?;
                arquivos.sort();
                roteiros.push(json!({ "slug": slug, "arquivos": arquivos }));
            }
        }
    }
    Ok(Json(json!({ "roteiros": roteiros })))
}

/// `GET /api/editor/acervo/{slug}/arquivo?path=...` (Exclusivo docente)
pub async fn ler_arquivo_handler(
    DocenteUser(_doc): DocenteUser,
    Path(slug): Path<String>,
    Query(q): Query<ArquivoQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let target = resolve_editor_path(&state.acervo_dir, &slug, &q.path)?;
    let conteudo = tokio::fs::read_to_string(&target).await.map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Arquivo não encontrado" })),
        )
    })?;
    Ok(Json(json!({ "path": q.path, "conteudo": conteudo })))
}

/// `PUT /api/editor/acervo/{slug}/arquivo` (Exclusivo docente)
/// Validates `roteiro.toml`, `questoes/*.md` or slides `.md` before writing to disk.
pub async fn salvar_arquivo_handler(
    DocenteUser(_doc): DocenteUser,
    Path(slug): Path<String>,
    State(state): State<AppState>,
    Json(req): Json<SalvarArquivoRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let target = resolve_editor_path(&state.acervo_dir, &slug, &req.path)?;
    validate_editor_content(&req.path, &req.conteudo)
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "erro": e }))))?;

    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(io_err)?;
    }
    tokio::fs::write(&target, req.conteudo.as_bytes())
        .await
        .map_err(io_err)?;

    Ok(Json(json!({ "salvo": true, "path": req.path })))
}

/// `POST /api/editor/acervo/{slug}/upload` (Exclusivo docente)
/// Converts PNG/JPEG/GIF/WebP images to WebP in pure Rust (`1280px` slide, `640px` alternativa),
/// preserving `.mp4` and `.webm` untouched.
pub async fn upload_midia_handler(
    DocenteUser(_doc): DocenteUser,
    Path(slug): Path<String>,
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    validate_slug(&slug)?;
    let mut modo = "slide".to_string();
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| bad_req(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "modo" {
            modo = field.text().await.map_err(|e| bad_req(e.to_string()))?;
        } else if name == "arquivo" {
            file_name = field.file_name().map(str::to_string);
            let data = field.bytes().await.map_err(|e| bad_req(e.to_string()))?;
            file_bytes = Some(data.to_vec());
        }
    }

    let orig_name = file_name.ok_or_else(|| bad_req("Campo 'arquivo' ausente"))?;
    let bytes = file_bytes.ok_or_else(|| bad_req("Arquivo vazio"))?;
    let safe_name = sanitize_filename(&orig_name)?;
    let lower = safe_name.to_ascii_lowercase();

    let ativos_dir = state.acervo_dir.join(&slug).join("ativos");
    tokio::fs::create_dir_all(&ativos_dir)
        .await
        .map_err(io_err)?;

    if lower.ends_with(".mp4") || lower.ends_with(".webm") {
        let dest = ativos_dir.join(&safe_name);
        tokio::fs::write(&dest, &bytes).await.map_err(io_err)?;
        return Ok(Json(json!({
            "ok": true,
            "arquivo": format!("ativos/{safe_name}"),
            "url": format!("/acervo/{slug}/ativos/{safe_name}"),
            "transcodificado": false
        })));
    }

    let max_width: u32 = if modo == "alternativa" { 640 } else { 1280 };
    let stem = StdPath::new(&safe_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("imagem");
    let dest_name = format!("{stem}.webp");
    let dest = ativos_dir.join(&dest_name);

    let webp_bytes = tokio::task::spawn_blocking(move || convert_to_webp(&bytes, max_width))
        .await
        .map_err(|e| bad_req(e.to_string()))?
        .map_err(bad_req)?;

    tokio::fs::write(&dest, &webp_bytes).await.map_err(io_err)?;

    Ok(Json(json!({
        "ok": true,
        "arquivo": format!("ativos/{dest_name}"),
        "url": format!("/acervo/{slug}/ativos/{dest_name}"),
        "bytes": webp_bytes.len(),
        "max_width": max_width
    })))
}

fn convert_to_webp(bytes: &[u8], max_width: u32) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("Imagem inválida: {e}"))?;
    let resized = if img.width() > max_width {
        let new_h = ((u64::from(img.height()) * u64::from(max_width)) / u64::from(img.width()))
            .max(1) as u32;
        img.resize_exact(max_width, new_h, FilterType::Lanczos3)
    } else {
        img
    };

    let mut out = Cursor::new(Vec::new());
    resized
        .write_to(&mut out, ImageFormat::WebP)
        .map_err(|e| format!("Erro ao codificar WebP: {e}"))?;
    Ok(out.into_inner())
}

fn validate_editor_content(rel_path: &str, conteudo: &str) -> Result<(), String> {
    if rel_path == "roteiro.toml" {
        parse_roteiro_toml(conteudo).map_err(|e| e.to_string())?;
    } else if rel_path.starts_with("questoes/") && rel_path.ends_with(".md") {
        parse_question_markdown(conteudo).map_err(|e| e.to_string())?;
    } else if rel_path.ends_with(".md") {
        parse_markdown_deck(conteudo).map_err(|e| e.to_string())?;
    } else {
        return Err("Extensão não editável (use roteiro.toml ou .md)".to_string());
    }
    Ok(())
}

fn validate_slug(slug: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if slug.is_empty()
        || slug.contains("..")
        || StdPath::new(slug)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(bad_req("Slug inválido"));
    }
    Ok(())
}

fn resolve_editor_path(
    acervo_dir: &StdPath,
    slug: &str,
    rel_path: &str,
) -> Result<std::path::PathBuf, (StatusCode, Json<Value>)> {
    validate_slug(slug)?;
    let p = StdPath::new(rel_path);
    if p.is_absolute()
        || rel_path.is_empty()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(bad_req("Caminho de arquivo inválido"));
    }
    Ok(acervo_dir.join(slug).join(p))
}

fn sanitize_filename(name: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let base = StdPath::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| bad_req("Nome de arquivo inválido"))?;
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() || clean.starts_with('.') {
        return Err(bad_req("Nome de arquivo inválido"));
    }
    Ok(clean)
}

fn collect_rel_files(
    base: &StdPath,
    dir: &StdPath,
    out: &mut Vec<String>,
) -> Result<(), std::io::Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            collect_rel_files(base, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn bad_req(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "erro": msg.into() })))
}

fn io_err(e: std::io::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}
