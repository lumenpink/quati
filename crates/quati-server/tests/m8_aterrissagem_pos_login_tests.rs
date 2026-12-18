//! #29 — Aterrissagem pós-autenticação.
//!
//! `GET /` e `GET /login` passam a olhar a sessão: sem sessão válida,
//! servem a tela de login; com sessão válida e `deve_trocar_senha = 1`,
//! permanecem na tela de login (troca forçada); com sessão válida e
//! senha em dia, respondem 303 para a nova página inicial `/inicio`,
//! que lista as sessões com links de painel e projeção.

use chrono::Utc;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct HttpResp {
    status: u16,
    location: Option<String>,
    set_cookie: Option<String>,
    body: String,
}

async fn http_req(
    addr: SocketAddr,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> HttpResp {
    let json_body = body.map(|b| b.to_string()).unwrap_or_default();
    let cookie_hdr = cookie
        .map(|c| format!("Cookie: {c}\r\n"))
        .unwrap_or_default();
    let req = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n{cookie_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
            json_body.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{cookie_hdr}Connection: close\r\n\r\n"
        )
    };
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();

    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let header = |nome: &str| {
        head.lines()
            .find(|l| l.to_ascii_lowercase().starts_with(nome))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_string())
    };
    HttpResp {
        status,
        location: header("location:"),
        set_cookie: header("set-cookie:")
            .map(|v| v.split(';').next().unwrap_or("").trim().to_string()),
        body: body_str.to_string(),
    }
}

async fn http_post(addr: SocketAddr, path: &str, cookie: Option<&str>, body: &Value) -> HttpResp {
    http_req(addr, "POST", path, cookie, Some(body)).await
}

async fn http_get(addr: SocketAddr, path: &str, cookie: Option<&str>) -> HttpResp {
    http_req(addr, "GET", path, cookie, None).await
}

async fn spawn_server(tag: &str) -> (SocketAddr, sqlx::SqlitePool, tokio::task::JoinHandle<()>) {
    let db_path = std::env::temp_dir().join(format!("quati_m8_{tag}_{}.db", std::process::id()));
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
async fn test_bootstrap_troca_de_senha_e_aterrissa_no_inicio() {
    let (addr, _pool, server) = spawn_server("fluxo").await;

    // Bootstrap: login genérico cria a conta com troca forçada.
    let login = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "quati" }),
    )
    .await;
    assert_eq!(login.status, 200, "bootstrap: {}", login.body);
    let cookie = login.set_cookie.expect("cookie do bootstrap");

    // Troca de senha (o servidor emite cookie novo).
    let troca = http_post(
        addr,
        "/api/auth/senha",
        Some(&cookie),
        &json!({ "senha_atual_ou_pin": "quati", "nova_senha": "minha-senha-pessoal" }),
    )
    .await;
    assert_eq!(troca.status, 200, "troca de senha: {}", troca.body);
    let cookie_novo = troca.set_cookie.expect("cookie novo apos a troca");

    // O relato: GET / com a sessão nova NÃO pode cair na tela de login.
    let raiz = http_get(addr, "/", Some(&cookie_novo)).await;
    assert_eq!(raiz.status, 303, "GET / pos-troca: {}", raiz.body);
    assert_eq!(raiz.location.as_deref(), Some("/inicio"));

    // Login subsequente com a senha nova: idem.
    let login2 = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "minha-senha-pessoal" }),
    )
    .await;
    assert_eq!(login2.status, 200, "login com senha nova: {}", login2.body);
    let cookie2 = login2.set_cookie.expect("cookie do segundo login");
    let raiz2 = http_get(addr, "/", Some(&cookie2)).await;
    assert_eq!(raiz2.status, 303);
    assert_eq!(raiz2.location.as_deref(), Some("/inicio"));

    // E /inicio é servida para quem está autenticada.
    let inicio = http_get(addr, "/inicio", Some(&cookie2)).await;
    assert_eq!(inicio.status, 200, "GET /inicio: {}", inicio.body);

    server.abort();
}

#[tokio::test]
async fn test_raiz_sem_sessao_serve_tela_de_login() {
    let (addr, _pool, server) = spawn_server("anonimo").await;

    for path in ["/", "/login"] {
        let r = http_get(addr, path, None).await;
        assert_eq!(r.status, 200, "GET {path} sem sessao");
        assert!(
            r.body.contains("Entrar na Aula"),
            "GET {path} sem sessao deve ser a tela de login"
        );
    }

    server.abort();
}

#[tokio::test]
async fn test_raiz_com_troca_pendente_permanece_no_login() {
    let (addr, _pool, server) = spawn_server("pendente").await;

    // Bootstrap deixa deve_trocar_senha = 1: GET / continua no login.
    let login = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "docente", "senha": "quati" }),
    )
    .await;
    assert_eq!(login.status, 200);
    let cookie = login.set_cookie.expect("cookie do bootstrap");

    let raiz = http_get(addr, "/", Some(&cookie)).await;
    assert_eq!(raiz.status, 200, "troca pendente nao redireciona");
    assert!(raiz.body.contains("Entrar na Aula"));

    server.abort();
}

#[tokio::test]
async fn test_next_local_respeitado_e_next_externo_ignorado() {
    // Endurecimento pós-mutação (fase 7): os mutantes do filtro do
    // ?next= sobreviviam sem este teste.
    let (addr, pool, server) = spawn_server("next").await;
    inserir_usuario(&pool, "doc1", "prof", "senha123").await;

    let login = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "prof", "senha": "senha123" }),
    )
    .await;
    assert_eq!(login.status, 200);
    let cookie = login.set_cookie.expect("cookie do login");

    // ?next= local é respeitado.
    let r = http_get(addr, "/?next=/docente/s1", Some(&cookie)).await;
    assert_eq!(r.status, 303);
    assert_eq!(r.location.as_deref(), Some("/docente/s1"));

    // ?next= protocol-relative (//host) NÃO é respeitado: cai no /inicio.
    let r = http_get(addr, "/?next=//evil.example", Some(&cookie)).await;
    assert_eq!(r.status, 303);
    assert_eq!(r.location.as_deref(), Some("/inicio"));

    // ?next= absoluto externo idem.
    let r = http_get(addr, "/login?next=https://evil.example", Some(&cookie)).await;
    assert_eq!(r.status, 303);
    assert_eq!(r.location.as_deref(), Some("/inicio"));

    server.abort();
}

#[tokio::test]
async fn test_inicio_lista_sessao_com_links_e_exige_sessao() {
    let (addr, pool, server) = spawn_server("inicio").await;
    inserir_usuario(&pool, "doc1", "prof", "senha123").await;

    let now = Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t713', '713', 2026, ?)",
    )
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO sessoes (id, turma_id, roteiro_slug, titulo, modo_participacao, formacao_grupos, status, fase, origin_node, updated_at) VALUES ('s1', 't713', 'cin-01', 'Cinemática', 'individual', 'manual', 'aguardando', 'aguardando', 'tablet', ?)")
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

    // Sem sessão, /inicio não é servida.
    let anon = http_get(addr, "/inicio", None).await;
    assert_ne!(anon.status, 200, "/inicio sem sessao nao pode ser servida");

    let login = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "prof", "senha": "senha123" }),
    )
    .await;
    assert_eq!(login.status, 200);
    let cookie = login.set_cookie.expect("cookie do login");

    let inicio = http_get(addr, "/inicio", Some(&cookie)).await;
    assert_eq!(inicio.status, 200, "GET /inicio: {}", inicio.body);
    assert!(inicio.body.contains("Cinemática"), "titulo da sessao");
    assert!(inicio.body.contains("713"), "nome da turma");
    assert!(inicio.body.contains("aguardando"), "fase da sessao");
    assert!(
        inicio.body.contains("href=\"/docente/s1\""),
        "link do painel docente"
    );
    assert!(
        inicio.body.contains("href=\"/projecao/s1\""),
        "link da projecao"
    );
    assert!(inicio.body.contains("href=\"/editor\""), "link do editor");

    server.abort();
}
