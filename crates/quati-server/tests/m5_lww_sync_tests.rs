use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::state::AppState;
use serde_json::{json, Value};
use sqlx::Row;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn test_m5_lww_bidirectional_conflict_resolution() {
    let base = std::env::temp_dir().join(format!("quati_m5_lww_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let db_path = base.join("quati.db");
    let pool = connect_and_migrate(&format!("sqlite://{}", db_path.display()))
        .await
        .unwrap();
    let mut state = AppState::with_acervo(pool.clone(), 1_000, base.join("acervo"));
    state.sync_token = "lww-token".to_string();

    // Seed turma t1 with newer timestamp 12:00:00Z
    sqlx::query("INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t1', '713 Atualizada', 2026, '2026-12-10T12:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();

    let app = app_router_with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Node sends stale t1 (11:00:00Z -> ignored) and new t2 (12:05:00Z -> applied)
    let body = json!({
        "origin_node": "editor-node-2",
        "since": "2026-12-10T11:30:00Z",
        "turmas": [
            { "id": "t1", "nome": "713 Velha", "ano_letivo": 2026, "updated_at": "2026-12-10T11:00:00Z" },
            { "id": "t2", "nome": "813 Nova", "ano_letivo": 2026, "updated_at": "2026-12-10T12:05:00Z" }
        ]
    })
    .to_string();

    let req = format!(
        "POST /api/sync/lww HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer lww-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();
    let (_, resp_body) = raw.split_once("\r\n\r\n").unwrap();
    let parsed: Value = serde_json::from_str(resp_body).unwrap();

    assert_eq!(parsed["aplicados"]["turmas"].as_u64().unwrap(), 1);
    assert_eq!(parsed["ignorados_por_lww"].as_u64().unwrap(), 1);

    let t1_row = sqlx::query("SELECT nome FROM turmas WHERE id = 't1'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(t1_row.get::<String, _>("nome"), "713 Atualizada");

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_dir_all(&base);
}
