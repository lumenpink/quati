use chrono::Utc;
use image::{ImageFormat, RgbImage};
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use std::io::Cursor;
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn http_raw(addr: SocketAddr, req_bytes: &[u8]) -> (u16, Option<String>, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req_bytes).await.unwrap();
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

async fn http_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> (u16, Option<String>, String) {
    let mut hdrs = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(c) = cookie {
        hdrs.push_str(&format!("Cookie: {c}\r\n"));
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
    http_raw(addr, hdrs.as_bytes()).await
}

#[tokio::test]
async fn test_m5_editor_validation_and_pure_rust_webp_upload() {
    let base = std::env::temp_dir().join(format!("quati_m5_editor_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let acervo_dir = base.join("acervo");
    std::fs::create_dir_all(&acervo_dir).unwrap();

    let db_path = base.join("quati.db");
    let pool = connect_and_migrate(&format!("sqlite://{}", db_path.display()))
        .await
        .unwrap();
    let state = AppState::with_acervo(pool.clone(), 1_000, acervo_dir.clone());
    let now = Utc::now().to_rfc3339();
    let hash = hash_password_phc("prof123", 1_000).unwrap();

    sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('doc1', 'prof', 'Docente', ?, 0, ?, 'docente', ?)")
        .bind(&hash)
        .bind(&now)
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

    let (st, doc_cookie_opt, _) = http_json(
        addr,
        "POST",
        "/api/auth/login",
        None,
        Some(&json!({ "username": "prof", "senha": "prof123" })),
    )
    .await;
    assert_eq!(st, 200);
    let doc_cookie = doc_cookie_opt.unwrap();

    // 1. Editor page renders < 50 KB
    let (st, _, ed_html) = http_json(addr, "GET", "/editor", Some(&doc_cookie), None).await;
    assert_eq!(st, 200);
    assert!(ed_html.len() < 50 * 1024);

    // 2. Reject invalid question (missing tipo) with 422
    let (st_422, _, _) = http_json(
        addr,
        "PUT",
        "/api/editor/acervo/cinematica/arquivo",
        Some(&doc_cookie),
        Some(&json!({
            "path": "questoes/q01.md",
            "conteudo": "+++\nid = \"q01\"\n+++\nSem tipo"
        })),
    )
    .await;
    assert_eq!(st_422, 422);

    // 3. Save valid TOML question -> 200 OK
    let (st_200, _, _) = http_json(
        addr,
        "PUT",
        "/api/editor/acervo/cinematica/arquivo",
        Some(&doc_cookie),
        Some(&json!({
            "path": "questoes/q01.md",
            "conteudo": "+++\nid = \"q01\"\ntipo = \"verdadeiro_falso\"\ncorreta = true\n+++\nAfirmação."
        })),
    )
    .await;
    assert_eq!(st_200, 200);

    // 4. Upload 1600x800 PNG -> converted & resized to 1280x640 WebP in pure Rust
    let big_img = RgbImage::new(1600, 800);
    let mut png_buf = Cursor::new(Vec::new());
    big_img.write_to(&mut png_buf, ImageFormat::Png).unwrap();
    let png_bytes = png_buf.into_inner();

    let boundary = "----QuatiBoundary123";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"modo\"\r\n\r\nslide\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"arquivo\"; filename=\"diagrama.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&png_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let mut req = format!(
        "POST /api/editor/acervo/cinematica/upload HTTP/1.1\r\nHost: localhost\r\nCookie: {doc_cookie}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(&body);

    let (st_up, _, up_resp) = http_raw(addr, &req).await;
    assert_eq!(st_up, 200, "upload resp: {up_resp}");
    assert!(up_resp.contains("ativos/diagrama.webp"));

    let saved_webp = acervo_dir.join("cinematica/ativos/diagrama.webp");
    assert!(saved_webp.exists());
    let decoded = image::open(&saved_webp).unwrap();
    assert_eq!(decoded.width(), 1280);
    assert_eq!(decoded.height(), 640);

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_dir_all(&base);
}
