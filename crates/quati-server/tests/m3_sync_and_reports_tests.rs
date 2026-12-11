use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn req(
    addr: SocketAddr,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> (u16, Option<String>, String) {
    let mut hdrs = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(t) = bearer {
        hdrs.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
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
async fn test_m3_sync_bearer_file_diff_and_reports() {
    let base = std::env::temp_dir().join(format!("quati_m3_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let acervo_dir = base.join("acervo");
    std::fs::create_dir_all(acervo_dir.join("cin-01/questoes")).unwrap();
    std::fs::write(
        acervo_dir.join("cin-01/roteiro.toml"),
        "titulo = \"Aula\"\n",
    )
    .unwrap();
    std::fs::write(acervo_dir.join("cin-01/questoes/q01.md"), "# Q1\n").unwrap();

    let db_path = base.join("quati.db");
    let pool = connect_and_migrate(&format!("sqlite://{}", db_path.display()))
        .await
        .unwrap();
    let mut state = AppState::with_acervo(pool.clone(), 1_000, acervo_dir);
    state.sync_token = "segredo-node-1".to_string();

    let hash = hash_password_phc("prof123", 1_000).unwrap();
    sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('doc1', 'prof', 'Docente', ?, 0, '2026-12-10T10:00:00Z', 'docente', '2026-12-10T10:00:00Z')")
        .bind(&hash)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('est1', 'ana', 'Ana', ?, 1, '2026-12-10T10:00:00Z', 'estudante', '2026-12-10T10:00:00Z')")
        .bind(&hash)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t713', '713', 2026, '2026-12-10T10:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessoes (id, turma_id, roteiro_slug, titulo, modo_participacao, formacao_grupos, status, fase, origin_node, updated_at) VALUES ('s1', 't713', 'cin-01', 'Cinemática', 'individual', 'manual', 'encerrada', 'encerrada', 'tablet', '2026-12-10T10:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO respostas (id, sessao_id, etapa_idx, questao_id, usuario_id, modo_submissao, payload_resposta, ordem_apresentada, tardia, correta, pontos_obtidos, tempo_resposta_ms, respondido_em, origin_node) VALUES ('r1', 's1', 0, 'q01', 'est1', 'individual', '{\"tipo\":\"multipla_escolha\",\"indices_canonicos\":[1]}', '[]', 0, 1, 950, 3000, '2026-12-10T10:05:00Z', 'tablet')")
        .execute(&pool)
        .await
        .unwrap();

    let app = app_router_with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // 1. Sync requires Bearer token
    let (st_unauth, _, _) = req(addr, "GET", "/api/sync/catalogo", None, None, None).await;
    assert_eq!(st_unauth, 401);

    let (st, _, cat_str) = req(
        addr,
        "GET",
        "/api/sync/catalogo",
        Some("segredo-node-1"),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    let cat: Value = serde_json::from_str(&cat_str).unwrap();
    assert_eq!(cat["acervo"].as_array().unwrap().len(), 2);

    // 2. Diff + individual file download + path traversal blocked
    let (st, _, diff_str) = req(
        addr,
        "POST",
        "/api/sync/assets/diff",
        Some("segredo-node-1"),
        None,
        Some(&json!({ "arquivos": [] })),
    )
    .await;
    assert_eq!(st, 200);
    assert!(diff_str.contains("cin-01/roteiro.toml"));
    assert!(diff_str.contains("cin-01/questoes/q01.md"));

    let (st, _, file_body) = req(
        addr,
        "GET",
        "/api/sync/acervo/cin-01/roteiro.toml",
        Some("segredo-node-1"),
        None,
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert!(file_body.contains("titulo = \"Aula\""));

    let (st_trav, _, _) = req(
        addr,
        "GET",
        "/api/sync/acervo/../quati.db",
        Some("segredo-node-1"),
        None,
        None,
    )
    .await;
    assert_eq!(st_trav, 400);

    // 3. Push sessoes reconciles newer password_updated_at and ignores older
    let (st, _, push_str) = req(
        addr,
        "POST",
        "/api/sync/sessoes",
        Some("segredo-node-1"),
        None,
        Some(&json!({
            "origin_node": "tablet-sala",
            "atualizacoes_senha": [
                {
                    "usuario_id": "est1",
                    "password_hash": "$pbkdf2-sha256$i=100000,l=32$abc$def",
                    "password_updated_at": "2026-12-10T11:00:00Z"
                }
            ],
            "sessoes": [
                { "sessao": { "id": "s1", "status": "encerrada" } }
            ]
        })),
    )
    .await;
    assert_eq!(st, 200);
    assert!(push_str.contains(r#""senhas_aplicadas":1"#));
    assert!(push_str.contains(r#""sessoes_recebidas":1"#));

    // 4. Reports (notas.csv & diagnostico.md)
    let (_, doc_cookie_opt, _) = req(
        addr,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(&json!({ "username": "prof", "senha": "prof123" })),
    )
    .await;
    let doc_cookie = doc_cookie_opt.unwrap();

    let (st, _, csv_body) = req(
        addr,
        "GET",
        "/api/sessao/s1/relatorios/notas.csv",
        None,
        Some(&doc_cookie),
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert!(csv_body.contains("ana;Ana;;0;q01;true;950;false;3000"));

    let (st, _, md_body) = req(
        addr,
        "GET",
        "/api/sessao/s1/relatorios/diagnostico.md",
        None,
        Some(&doc_cookie),
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert!(md_body.contains("Acerto: 1/1 (100.0%)"));

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_dir_all(&base);
}
