//! #17 — Precache progressivo: manifesto com sha-256, retomada via Range,
//! progresso/prontidão da turma e limite de taxa por cliente.

use chrono::Utc;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn http_req(
    addr: SocketAddr,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    extra_hdr: Option<&str>,
    body: Option<&Value>,
) -> (u16, Option<String>, Vec<u8>) {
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
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .unwrap_or(raw.len());
    let head = String::from_utf8_lossy(&raw[..pos]).to_string();
    let resp_body = raw[pos..].to_vec();
    let (head, resp_body) = (head.as_str(), resp_body);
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
    (status, set_cookie, resp_body)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

struct Fixture {
    addr: SocketAddr,
    server: tokio::task::JoinHandle<()>,
    pool: sqlx::SqlitePool,
    base: std::path::PathBuf,
    doc_cookie: String,
    est1_cookie: String,
    est2_cookie: String,
    sessao_id: String,
}

async fn montar(taxa_kbps: u64, clip: Vec<u8>) -> Fixture {
    let base = std::env::temp_dir().join(format!(
        "quati_m4_test_{}_{}",
        std::process::id(),
        taxa_kbps
    ));
    let _ = std::fs::remove_dir_all(&base);
    let acervo_dir = base.join("acervo");
    let slug_dir = acervo_dir.join("cin-01");
    let ativos_dir = slug_dir.join("ativos");
    std::fs::create_dir_all(&ativos_dir).unwrap();
    std::fs::write(ativos_dir.join("clip.mp4"), &clip).unwrap();
    std::fs::write(ativos_dir.join("foto.webp"), b"WEBP-falso-123").unwrap();
    std::fs::write(
        slug_dir.join("roteiro.toml"),
        "titulo = \"Cinemática\"\n[[etapas]]\ntipo = \"slides\"\narquivo = \"s.md\"\n[[etapas]]\ntipo = \"questao\"\narquivo = \"q1.md\"\n",
    )
    .unwrap();
    std::fs::write(
        slug_dir.join("s.md"),
        "+++\ntitle = \"Aula\"\n+++\n# Slide 1\nTexto\n",
    )
    .unwrap();
    std::fs::write(
        slug_dir.join("q1.md"),
        "+++\nid = \"q1\"\ntipo = \"multipla_escolha\"\n[[alternativas]]\ntexto = \"A\"\ncorreta = true\n[[alternativas]]\ntexto = \"B\"\ncorreta = false\n+++\nEnunciado 1",
    )
    .unwrap();

    let db_path = base.join("quati.db");
    let pool = connect_and_migrate(&format!("sqlite://{}", db_path.display()))
        .await
        .unwrap();
    let mut state = AppState::with_acervo(pool.clone(), 1_000, acervo_dir);
    state.precache_config.taxa_kbps = taxa_kbps;
    state.precache_config.jitter_max_ms = 0;

    let now = Utc::now().to_rfc3339();
    let hash = hash_password_phc("prof123", 1_000).unwrap();
    sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('doc1', 'prof', 'Docente', ?, 0, ?, 'docente', ?)")
        .bind(&hash).bind(&now).bind(&now).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t713', '713', 2026, ?)",
    )
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();
    for (uid, uname) in [("est1", "ana.s"), ("est2", "bruno.c")] {
        let h = hash_password_phc("init123", 1_000).unwrap();
        sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES (?, ?, ?, ?, 0, ?, 'estudante', ?)")
            .bind(uid).bind(uname).bind(uname).bind(&h).bind(&now).bind(&now).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO turma_membros (turma_id, usuario_id, updated_at) VALUES ('t713', ?, ?)",
        )
        .bind(uid)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
    }

    let app = app_router_with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let login = |user: &'static str| async move {
        let (st, cookie, _) = http_req(
            addr,
            "POST",
            "/api/auth/login",
            None,
            None,
            Some(&json!({ "username": user, "senha": if user == "prof" { "prof123" } else { "init123" } })),
        )
        .await;
        assert_eq!(st, 200);
        cookie.unwrap()
    };
    let doc_cookie = login("prof").await;
    let est1_cookie = login("ana.s").await;
    let est2_cookie = login("bruno.c").await;

    let (st, _, resp) = http_req(
        addr,
        "POST",
        "/api/sessoes",
        Some(&doc_cookie),
        None,
        Some(
            &json!({ "turma_id": "t713", "roteiro_slug": "cin-01", "precache_limiar_percent": 90 }),
        ),
    )
    .await;
    assert_eq!(st, 200, "criar sessão: {}", String::from_utf8_lossy(&resp));
    let sessao_id = serde_json::from_slice::<Value>(&resp).unwrap()["sessao_id"]
        .as_str()
        .unwrap()
        .to_string();

    Fixture {
        addr,
        server,
        pool,
        base,
        doc_cookie,
        est1_cookie,
        est2_cookie,
        sessao_id,
    }
}

impl Fixture {
    async fn encerrar(self) {
        self.server.abort();
        self.pool.close().await;
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[tokio::test]
async fn test_m4_manifesto_range_progresso_e_portao() {
    let clip: Vec<u8> = (0u8..64).collect();
    let fx = montar(0, clip.clone()).await;
    let sid = fx.sessao_id.clone();

    // 1. Manifesto: imagem + vídeo, hash conferível manualmente
    let (st, _, body) = http_req(
        fx.addr,
        "GET",
        &format!("/api/sessao/{sid}/precache/manifesto"),
        Some(&fx.est1_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    let man: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(man["limiar_percent"], 90);
    let assets = man["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 2);
    let video = assets
        .iter()
        .find(|a| a["path"] == "ativos/clip.mp4")
        .expect("clip.mp4 no manifesto");
    assert_eq!(video["tipo"], "video");
    assert_eq!(video["pesado"], true);
    assert_eq!(video["bytes"], clip.len() as u64);
    assert_eq!(video["sha256"], sha256_hex(&clip));
    assert_eq!(video["url"], "/acervo/cin-01/ativos/clip.mp4");
    let foto = assets
        .iter()
        .find(|a| a["path"] == "ativos/foto.webp")
        .expect("foto.webp no manifesto");
    assert_eq!(foto["tipo"], "imagem");
    assert_eq!(foto["pesado"], false);

    // 2. Página do estudante continua < 50 KB e carrega o cliente de precache
    let (st, _, sala_html) = http_req(
        fx.addr,
        "GET",
        &format!("/sala/{sid}"),
        Some(&fx.est1_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert!(
        sala_html.len() < 50 * 1024,
        "sala: {} bytes",
        sala_html.len()
    );
    let sala_html = String::from_utf8_lossy(&sala_html);
    assert!(sala_html.contains("precache/manifesto"));

    // 3. Retomada via Range: duas fatias remontam o arquivo, hash confere
    let (st, _, parte1) = http_req(
        fx.addr,
        "GET",
        "/acervo/cin-01/ativos/clip.mp4",
        Some(&fx.est1_cookie),
        Some("Range: bytes=0-9"),
        None,
    )
    .await;
    assert_eq!(st, 206);
    assert_eq!(parte1, clip[0..10]);
    let (st, _, parte2) = http_req(
        fx.addr,
        "GET",
        "/acervo/cin-01/ativos/clip.mp4",
        Some(&fx.est1_cookie),
        Some("Range: bytes=10-"),
        None,
    )
    .await;
    assert_eq!(st, 206);
    let mut remontado = parte1;
    remontado.extend_from_slice(&parte2);
    assert_eq!(remontado, clip);
    assert_eq!(sha256_hex(&remontado), sha256_hex(&clip));

    // 4. Progresso: est1 pronto, est2 parcial → prontidão 1/2 = 50% < limiar 90%
    let (st, _, _) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{sid}/precache/progresso"),
        Some(&fx.est1_cookie),
        None,
        Some(&json!({ "prontos": 2, "total": 2 })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _, _) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{sid}/precache/progresso"),
        Some(&fx.est2_cookie),
        None,
        Some(&json!({ "prontos": 1, "total": 2 })),
    )
    .await;
    assert_eq!(st, 200);

    let (st, _, body) = http_req(
        fx.addr,
        "GET",
        &format!("/api/sessao/{sid}/precache/prontidao"),
        Some(&fx.doc_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    let pron: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(pron["prontos_clientes"], 1);
    assert_eq!(pron["total_clientes"], 2);
    assert_eq!(pron["percent"], 50);
    assert_eq!(pron["limiar_percent"], 90);
    assert_eq!(pron["portao_liberado"], false);

    // Estudante não acessa a prontidão detalhada
    let (st, _, _) = http_req(
        fx.addr,
        "GET",
        &format!("/api/sessao/{sid}/precache/prontidao"),
        Some(&fx.est1_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, 403);

    // 5. Abrir questão não bloqueia, mas expõe a prontidão (versão leve é no cliente)
    let (st, _, _) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{sid}/controle"),
        Some(&fx.doc_cookie),
        None,
        Some(&json!({ "acao": "ir_etapa", "etapa_idx": 1 })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _, body) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{sid}/controle"),
        Some(&fx.doc_cookie),
        None,
        Some(&json!({ "acao": "abrir_questao" })),
    )
    .await;
    assert_eq!(st, 200, "abrir questão: {}", String::from_utf8_lossy(&body));
    let abrir: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(abrir["precache"]["percent"], 50);
    assert_eq!(abrir["precache"]["portao_liberado"], false);

    // 6. Painel docente exibe o cartão de prontidão e continua < 50 KB
    let (st, _, doc_html) = http_req(
        fx.addr,
        "GET",
        &format!("/docente/{sid}"),
        Some(&fx.doc_cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert!(doc_html.len() < 50 * 1024);
    assert!(String::from_utf8_lossy(&doc_html).contains("Precache da Turma"));

    fx.encerrar().await;
}

#[tokio::test]
async fn test_m4_limite_de_taxa_por_cliente() {
    // 256 KiB a 256 KiB/s por cliente: a entrega completa deve demorar ~1s
    // (pacing por fatias de 32 KiB), e o conteúdo chega íntegro.
    let clip: Vec<u8> = (0..256 * 1024).map(|i| (i % 251) as u8).collect();
    let fx = montar(256, clip.clone()).await;

    let inicio = Instant::now();
    let (st, _, body) = http_req(
        fx.addr,
        "GET",
        "/acervo/cin-01/ativos/clip.mp4",
        Some(&fx.est1_cookie),
        Some("X-Quati-Cliente: cliente-teste-taxa"),
        None,
    )
    .await;
    let dur = inicio.elapsed();
    assert_eq!(st, 200);
    assert_eq!(body.len(), clip.len());
    assert_eq!(sha256_hex(&body), sha256_hex(&clip));
    assert!(
        dur.as_millis() >= 700,
        "download deveria ser limitado pela taxa, levou {dur:?}"
    );

    fx.encerrar().await;
}
