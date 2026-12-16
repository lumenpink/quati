//! #23 — Bootstrap de primeiro acesso.
//!
//! Instalação nova (tabela `usuarios` vazia) aceita o login genérico
//! predefinido e documentado (`docente`/`quati`), criando a conta docente
//! inicial com `deve_trocar_senha` forçado. Com qualquer usuário real no
//! banco, a credencial genérica é recusada (fail-closed).

use chrono::Utc;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn http_post(
    addr: SocketAddr,
    path: &str,
    cookie: Option<&str>,
    body: &Value,
) -> (u16, Option<String>, Value) {
    let json_body = body.to_string();
    let cookie_hdr = cookie
        .map(|c| format!("Cookie: {c}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n{cookie_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
        json_body.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();

    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap_or((&raw, "{}"));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let set_cookie = head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.split(';').next().unwrap_or("").trim().to_string());
    let parsed_body = serde_json::from_str(body_str).unwrap_or(Value::Null);
    (status, set_cookie, parsed_body)
}

async fn spawn_server(tag: &str) -> (SocketAddr, sqlx::SqlitePool, tokio::task::JoinHandle<()>) {
    let db_path = std::env::temp_dir().join(format!(
        "quati_m6_{tag}_{}.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&db_path);
    let url = format!("sqlite://{}", db_path.display());
    let pool = connect_and_migrate(&url).await.unwrap();
    let state = AppState::new(pool.clone(), 1_000);
    let app = app_router_with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, pool, server)
}

async fn inserir_usuario(pool: &sqlx::SqlitePool, id: &str, username: &str, senha: &str) {
    let now = Utc::now().to_rfc3339();
    let hash = hash_password_phc(senha, 1_000).unwrap();
    sqlx::query(
        "INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES (?, ?, ?, ?, 0, ?, 'docente', ?)",
    )
    .bind(id)
    .bind(username)
    .bind(username)
    .bind(&hash)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn test_bootstrap_banco_vazio_login_generico_e_troca_forcada() {
    let (addr, pool, server) = spawn_server("vazio").await;

    // Banco vazio: o login genérico documentado funciona.
    let (st, cookie, body) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "quati" }),
    )
    .await;
    assert_eq!(st, 200, "login generico em banco vazio: {body}");
    assert_eq!(body["papel"], "docente");
    assert_eq!(body["deve_trocar_senha"], true);
    let cookie = cookie.expect("sessao do bootstrap deve vir com cookie");

    // A conta inicial existe de verdade no banco, marcada para troca.
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usuarios")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 1);

    // Troca de senha usando a senha genérica como atual (fluxo existente).
    let (st, _, body) = http_post(
        addr,
        "/api/auth/senha",
        Some(&cookie),
        &json!({ "senha_atual_ou_pin": "quati", "nova_senha": "minha-senha-pessoal" }),
    )
    .await;
    assert_eq!(st, 200, "troca de senha do primeiro acesso: {body}");

    // Depois da troca, a senha pessoal entra e a genérica é recusada.
    let (st, _, body) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "minha-senha-pessoal" }),
    )
    .await;
    assert_eq!(st, 200, "login com a senha pessoal: {body}");
    assert_eq!(body["deve_trocar_senha"], false);

    let (st, _, _) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "quati" }),
    )
    .await;
    assert_eq!(st, 401, "credencial generica deve morrer apos a troca");

    server.abort();
}

#[tokio::test]
async fn test_bootstrap_recusado_quando_ja_existe_usuario() {
    let (addr, pool, server) = spawn_server("com_usuario").await;
    inserir_usuario(&pool, "doc1", "prof", "senha123").await;

    // Com usuário real no banco, a credencial genérica é recusada.
    let (st, _, _) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "quati" }),
    )
    .await;
    assert_eq!(st, 401, "generica deve ser recusada com usuarios no banco");

    // E nenhum usuário extra foi criado pela tentativa.
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usuarios")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 1);

    server.abort();
}

#[tokio::test]
async fn test_login_normal_permanece_intacto() {
    let (addr, pool, server) = spawn_server("normal").await;
    inserir_usuario(&pool, "doc1", "prof", "senha123").await;

    let (st, cookie, body) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "prof", "senha": "senha123" }),
    )
    .await;
    assert_eq!(st, 200, "login normal: {body}");
    assert_eq!(body["deve_trocar_senha"], false);
    assert!(cookie.is_some());

    let (st, _, _) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "prof", "senha": "errada" }),
    )
    .await;
    assert_eq!(st, 401);

    server.abort();
}
