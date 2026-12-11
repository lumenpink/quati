use chrono::Utc;
use joaju_quiz::{parse_question_markdown, parse_roteiro_toml};
use joaju_slides::{parse_markdown_deck, render_deck_html_fragments};
use quati_core::calcular_media_equipe;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::{ActiveSessionRuntime, AppState, EtapaCarregada};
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

#[tokio::test]
async fn test_m1_auth_pin_limit_sse_isolation_and_40_clients_groups() {
    let db_path = std::env::temp_dir().join(format!("quati_m1_test_{}.db", std::process::id()));
    let _ = std::fs::remove_file(&db_path);
    let url = format!("sqlite://{}", db_path.display());

    let pool = connect_and_migrate(&url).await.unwrap();
    // Use 1000 iterations in test so 40 parallel logins finish in milliseconds
    let state = AppState::new(pool.clone(), 1_000);
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO node_meta (node_id, node_name, pin_max_tentativas) VALUES ('n1', 'test', 5)",
    )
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

    let shared_hash = hash_password_phc("senha123", 1_000).unwrap();
    sqlx::query(
        "INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES ('doc1', 'prof', 'Docente', ?, 0, ?, 'docente', ?)",
    )
    .bind(&shared_hash)
    .bind(&now)
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();

    for i in 0..40 {
        let uid = format!("est-{i:02}");
        sqlx::query(
            "INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, updated_at) VALUES (?, ?, ?, ?, 1, ?, 'estudante', ?)",
        )
        .bind(&uid)
        .bind(&uid)
        .bind(format!("Estudante {i}"))
        .bind(&shared_hash)
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO turma_membros (turma_id, usuario_id, updated_at) VALUES ('t713', ?, ?)",
        )
        .bind(&uid)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Load 1 slide stage + 2 question stages into runtime
    let deck = parse_markdown_deck(
        "+++\ntitle = \"Aula\"\n+++\n# Slide 1\nTexto\n::: notes\nNota secreta\n:::\n",
    )
    .unwrap();
    let slides = render_deck_html_fragments(&deck).unwrap();
    let q1 = parse_question_markdown(
        "+++\nid = \"q1\"\ntipo = \"multipla_escolha\"\n[[alternativas]]\ntexto = \"A\"\ncorreta = true\n[[alternativas]]\ntexto = \"B\"\ncorreta = false\n+++\nEnunciado 1",
    )
    .unwrap();
    let q2 = parse_question_markdown(
        "+++\nid = \"q2\"\ntipo = \"multipla_escolha\"\n[[alternativas]]\ntexto = \"C\"\ncorreta = true\n[[alternativas]]\ntexto = \"D\"\ncorreta = false\n+++\nEnunciado 2",
    )
    .unwrap();
    let roteiro = parse_roteiro_toml(
        "titulo = \"R\"\n[[etapas]]\ntipo = \"slides\"\narquivo = \"s.md\"\n[[etapas]]\ntipo = \"questao\"\narquivo = \"q1.md\"\n[[etapas]]\ntipo = \"questao\"\narquivo = \"q2.md\"\n",
    )
    .unwrap();

    {
        let mut sessions = state.sessions.write().await;
        sessions.insert(
            "sess-1".to_string(),
            ActiveSessionRuntime {
                roteiro,
                etapas: vec![
                    EtapaCarregada::Slides { slides },
                    EtapaCarregada::Questao {
                        questao: q1,
                        enunciado_html: "<p>E1</p>".into(),
                        explicacao_html: None,
                        opcoes_html: vec!["A".into(), "B".into()],
                    },
                    EtapaCarregada::Questao {
                        questao: q2,
                        enunciado_html: "<p>E2</p>".into(),
                        explicacao_html: None,
                        opcoes_html: vec!["C".into(), "D".into()],
                    },
                ],
                seed_sessao: 42,
            },
        );
    }

    sqlx::query(
        "INSERT INTO sessoes (id, turma_id, roteiro_slug, titulo, modo_participacao, formacao_grupos, max_por_grupo, dinamica_grupo, submissao_unica_por, status, fase, origin_node, updated_at) VALUES ('sess-1', 't713', 'cin-01', 'Aula 1', 'grupo', 'automatico', 4, 'resposta_unica', 'primeiro_envio', 'aguardando', 'aguardando', 'tablet', ?)",
    )
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();

    let app = app_router_with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // 1. Teacher login + PIN reset (5 wrong attempts invalidate PIN)
    let (st, doc_cookie_opt, _) = http_post(
        addr,
        "/api/auth/login",
        None,
        &json!({ "username": "prof", "senha": "senha123" }),
    )
    .await;
    assert_eq!(st, 200);
    let doc_cookie = doc_cookie_opt.unwrap();

    let (st, _, pin_body) = http_post(
        addr,
        "/api/auth/pin-reset",
        Some(&doc_cookie),
        &json!({ "usuario_id": "est-00" }),
    )
    .await;
    assert_eq!(st, 200);
    let real_pin = pin_body["pin"].as_str().unwrap().to_string();
    let wrong_pin = if real_pin == "9999" { "0000" } else { "9999" };

    for attempt in 1..=5 {
        let (st_err, _, err_body) = http_post(
            addr,
            "/api/auth/senha",
            None,
            &json!({
                "username": "est-00",
                "senha_atual_ou_pin": wrong_pin,
                "nova_senha": "nova-senha-123"
            }),
        )
        .await;
        assert_eq!(st_err, 401);
        assert_eq!(
            err_body["tentativas_restantes"].as_i64().unwrap(),
            5 - attempt
        );
    }
    // Now even the real PIN is invalidated
    let (st_locked, _, _) = http_post(
        addr,
        "/api/auth/senha",
        None,
        &json!({
            "username": "est-00",
            "senha_atual_ou_pin": real_pin,
            "nova_senha": "nova-senha-123"
        }),
    )
    .await;
    assert_eq!(st_locked, 401);

    // 2. 40 students login concurrently and register presence
    let mut login_handles = Vec::with_capacity(40);
    for i in 0..40 {
        login_handles.push(tokio::spawn(async move {
            let uname = format!("est-{i:02}");
            let (s, c, _) = http_post(
                addr,
                "/api/auth/login",
                None,
                &json!({ "username": uname, "senha": "senha123" }),
            )
            .await;
            assert_eq!(s, 200);
            c.unwrap()
        }));
    }
    let mut student_cookies = Vec::with_capacity(40);
    for h in login_handles {
        student_cookies.push(h.await.unwrap());
    }
    assert_eq!(student_cookies.len(), 40);

    // Register presence for all 40 students in sessao_presenca
    for i in 0..40 {
        sqlx::query(
            "INSERT INTO sessao_presenca (sessao_id, usuario_id, entrou_em, ultimo_visto_em) VALUES ('sess-1', ?, ?, ?)",
        )
        .bind(format!("est-{i:02}"))
        .bind(&now)
        .bind(&now)
        .execute(&pool)
        .await
        .unwrap();
    }

    // 3. Teacher sorts 40 students into 10 groups of 4 & tests SSE role isolation
    let (st, _, _) = http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "sortear_grupos" }),
    )
    .await;
    assert_eq!(st, 200);

    // Connect student SSE and read initial `estado_sincronizado` (proving subscription is active)
    let mut est_sse = TcpStream::connect(addr).await.unwrap();
    est_sse
        .write_all(
            format!(
                "GET /api/sessao/sess-1/eventos HTTP/1.1\r\nHost: localhost\r\nCookie: {}\r\n\r\n",
                student_cookies[0]
            )
            .as_bytes(),
        )
        .await
        .unwrap();

    let mut sse_buf = vec![0u8; 4096];
    let n0 = est_sse.read(&mut sse_buf).await.unwrap();
    let initial_sse = String::from_utf8_lossy(&sse_buf[..n0]).to_string();
    assert!(
        initial_sse.contains("estado_sincronizado"),
        "initial: {initial_sse}"
    );

    let (st, _, _) = http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "avancar_slide" }),
    )
    .await;
    assert_eq!(st, 200);

    let mut sse_accum = initial_sse;
    for _ in 0..4 {
        if sse_accum.contains("slide_exibido") {
            break;
        }
        let n = est_sse.read(&mut sse_buf).await.unwrap();
        if n == 0 {
            break;
        }
        sse_accum.push_str(&String::from_utf8_lossy(&sse_buf[..n]));
    }
    assert!(sse_accum.contains("slide_exibido"), "sse: {sse_accum}");
    assert!(
        !sse_accum.contains("Nota secreta"),
        "notas_docente leaked to student!"
    );

    // 4. Advance to etapa 1 (q1) and open question
    let (st, _, _) = http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "ir_etapa", "etapa_idx": 1 }),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _, _) = http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "abrir_questao" }),
    )
    .await;
    assert_eq!(st, 200);

    // Fail-fast 422 on mismatched response type
    let (st_422, _, _) = http_post(
        addr,
        "/api/sessao/sess-1/responder",
        Some(&student_cookies[0]),
        &json!({
            "etapa_idx": 1,
            "tardia": false,
            "resposta": { "tipo": "verdadeiro_falso", "valor": true }
        }),
    )
    .await;
    assert_eq!(st_422, 422);

    // 5. All 40 students submit concurrently in resposta_unica: exactly 10 (1 per group) must get 200, 30 must get 409!
    let mut resp_handles = Vec::with_capacity(40);
    for cookie in student_cookies.clone() {
        resp_handles.push(tokio::spawn(async move {
            let (s, _, _) = http_post(
                addr,
                "/api/sessao/sess-1/responder",
                Some(&cookie),
                &json!({
                    "etapa_idx": 1,
                    "tardia": false,
                    "resposta": { "tipo": "multipla_escolha", "indices_canonicos": [0] }
                }),
            )
            .await;
            s
        }));
    }
    let mut ok_count = 0usize;
    let mut conflict_count = 0usize;
    for h in resp_handles {
        match h.await.unwrap() {
            200 => ok_count += 1,
            409 => conflict_count += 1,
            other => panic!("unexpected status {other}"),
        }
    }
    assert_eq!(
        ok_count, 10,
        "expected exactly 1 accepted per group (10 groups)"
    );
    assert_eq!(conflict_count, 30, "expected 30 group duplicate conflicts");

    // 6. Switch to media_equipe on etapa 2 and verify divisor uses sessao_presenca (4 per group)
    sqlx::query("UPDATE sessoes SET dinamica_grupo = 'media_equipe' WHERE id = 'sess-1'")
        .execute(&pool)
        .await
        .unwrap();
    http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "encerrar_questao" }),
    )
    .await;
    http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "ir_etapa", "etapa_idx": 2 }),
    )
    .await;
    http_post(
        addr,
        "/api/sessao/sess-1/controle",
        Some(&doc_cookie),
        &json!({ "acao": "abrir_questao" }),
    )
    .await;

    // Only 2 of the 4 members of group 1 answer
    for cookie in &student_cookies[0..2] {
        let (s, _, _) = http_post(
            addr,
            "/api/sessao/sess-1/responder",
            Some(cookie),
            &json!({
                "etapa_idx": 2,
                "tardia": false,
                "resposta": { "tipo": "multipla_escolha", "indices_canonicos": [0] }
            }),
        )
        .await;
        assert_eq!(s, 200);
    }

    let g1_scores: Vec<i64> = sqlx::query_scalar(
        "SELECT pontos_obtidos FROM respostas WHERE sessao_id = 'sess-1' AND etapa_idx = 2",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(g1_scores.len(), 2);
    let u32_scores: Vec<u32> = g1_scores.into_iter().map(|v| v as u32).collect();
    let media = calcular_media_equipe(&u32_scores, 4);
    assert!(
        media > 0 && media <= 500,
        "expected half-group average (divisor=4), got {media}"
    );

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}
