use chrono::Utc;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn http_req(
    addr: SocketAddr,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    extra_hdr: Option<&str>,
    body: Option<&Value>,
) -> (u16, Option<String>, String) {
    let mut hdrs = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(c) = cookie {
        hdrs.push_str(&format!("Cookie: {c}\r\n"));
    }
    if let Some(h) = extra_hdr {
        hdrs.push_str(&format!("{h}\r\n"));
    }
    let body_str = body.map(|b| b.to_string()).unwrap_or_default();
    if body.is_some() {
        hdrs.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body_str.len()
        ));
    }
    hdrs.push_str("\r\n");
    hdrs.push_str(&body_str);

    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(hdrs.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();

    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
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
    (status, set_cookie, resp_body.to_string())
}

#[tokio::test]
async fn test_m2_ssr_under_50kb_csv_import_and_range_requests() {
    let base = std::env::temp_dir().join(format!("quati_m2_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let acervo_dir = base.join("acervo");
    let ativos_dir = acervo_dir.join("cin-01/ativos");
    std::fs::create_dir_all(&ativos_dir).unwrap();
    std::fs::write(ativos_dir.join("clip.mp4"), b"0123456789ABCDEF").unwrap();

    let db_path = base.join("quati.db");
    let pool = connect_and_migrate(&format!("sqlite://{}", db_path.display()))
        .await
        .unwrap();
    let state = AppState::with_acervo(pool.clone(), 1_000, acervo_dir);
    let now = Utc::now().to_rfc3339();
    let hash = hash_password_phc("prof123", 1_000).unwrap();

    sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('doc1', 'prof', 'Docente', ?, 0, ?, 'docente', ?)")
        .bind(&hash)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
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

    let app = app_router_with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // 1. Login page < 50 KB
    let (st, _, login_html) = http_req(addr, "GET", "/login", None, None, None).await;
    assert_eq!(st, 200);
    assert!(login_html.len() < 50 * 1024);

    // 2. Teacher login + CSV import by turma
    let (st, doc_cookie_opt, _) = http_req(
        addr,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(&json!({ "username": "prof", "senha": "prof123" })),
    )
    .await;
    assert_eq!(st, 200);
    let doc_cookie = doc_cookie_opt.unwrap();

    let csv = "username;nome_exibicao;senha_inicial;turma\nana.s;Ana Silva;init123;713\nbruno.c;Bruno Costa;init456;713\n";
    let (st, _, csv_resp) = http_req(
        addr,
        "POST",
        "/api/admin/turmas/importar-csv",
        Some(&doc_cookie),
        None,
        Some(&json!({ "csv": csv })),
    )
    .await;
    assert_eq!(st, 200);
    assert!(csv_resp.contains(r#""importados":2"#));

    // 3. Imported student login + student SSR < 50 KB + 403 on teacher panel
    let (st, est_cookie_opt, _) = http_req(
        addr,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(&json!({ "username": "ana.s", "senha": "init123" })),
    )
    .await;
    assert_eq!(st, 200);
    let est_cookie = est_cookie_opt.unwrap();

    let (st, _, sala_html) = http_req(addr, "GET", "/sala/s1", Some(&est_cookie), None, None).await;
    assert_eq!(st, 200);
    assert!(sala_html.len() < 50 * 1024);
    assert!(sala_html.contains("performance.now()"));

    let (st_403, _, _) = http_req(addr, "GET", "/docente/s1", Some(&est_cookie), None, None).await;
    assert_eq!(st_403, 403);

    let (st, _, doc_html) =
        http_req(addr, "GET", "/docente/s1", Some(&doc_cookie), None, None).await;
    assert_eq!(st, 200);
    assert!(doc_html.len() < 50 * 1024);

    let (st, _, proj_html) =
        http_req(addr, "GET", "/projecao/s1", Some(&doc_cookie), None, None).await;
    assert_eq!(st, 200);
    assert!(proj_html.len() < 50 * 1024);

    // 4. Range Request on local media
    let (st, _, partial) = http_req(
        addr,
        "GET",
        "/acervo/cin-01/ativos/clip.mp4",
        None,
        Some("Range: bytes=0-4"),
        None,
    )
    .await;
    assert_eq!(st, 206);
    assert_eq!(partial, "01234");

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_dir_all(&base);
}
