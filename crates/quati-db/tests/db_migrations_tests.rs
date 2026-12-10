use quati_db::connect_and_migrate;
use sqlx::Row;

#[tokio::test]
async fn test_wal_mode_foreign_keys_and_partial_unique_index() {
    let temp_dir = std::env::temp_dir();
    let db_path = temp_dir.join(format!("quati_test_{}.db", std::process::id()));
    let _ = std::fs::remove_file(&db_path);
    let url = format!("sqlite://{}", db_path.display());

    let pool = connect_and_migrate(&url)
        .await
        .expect("should connect and run migrations");

    let mode: String = sqlx::query_scalar("PRAGMA journal_mode;")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(mode.to_lowercase(), "wal");

    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys;")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(fk, 1);

    // Seed turma, 2 students, session, and group
    sqlx::query("INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t1', '713', 2026, '2026-12-10T00:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    for uid in ["u1", "u2"] {
        sqlx::query("INSERT INTO usuarios (id, username, nome_exibicao, password_hash, password_updated_at, papel, updated_at) VALUES (?, ?, ?, 'hash', '2026-12-10T00:00:00Z', 'estudante', '2026-12-10T00:00:00Z')")
            .bind(uid)
            .bind(uid)
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO sessoes (id, turma_id, roteiro_slug, titulo, modo_participacao, formacao_grupos, status, fase, origin_node, updated_at) VALUES ('s1', 't1', 'cin-01', 'Aula 1', 'grupo', 'manual', 'em_andamento', 'questao_aberta', 'tablet', '2026-12-10T00:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessao_grupos (id, sessao_id, nome, updated_at) VALUES ('g1', 's1', 'Equipe 1', '2026-12-10T00:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();

    // First group submission in resposta_unica succeeds
    sqlx::query("INSERT INTO respostas (id, sessao_id, etapa_idx, questao_id, usuario_id, grupo_id, modo_submissao, payload_resposta, ordem_apresentada, tempo_resposta_ms, respondido_em, origin_node) VALUES ('r1', 's1', 0, 'q1', 'u1', 'g1', 'resposta_unica', '{}', '[]', 1200, '2026-12-10T00:00:01Z', 'tablet')")
        .execute(&pool)
        .await
        .unwrap();

    // Second group submission in resposta_unica for same (s1, 0, g1) must fail
    let dup = sqlx::query("INSERT INTO respostas (id, sessao_id, etapa_idx, questao_id, usuario_id, grupo_id, modo_submissao, payload_resposta, ordem_apresentada, tempo_resposta_ms, respondido_em, origin_node) VALUES ('r2', 's1', 0, 'q1', 'u2', 'g1', 'resposta_unica', '{}', '[]', 1300, '2026-12-10T00:00:02Z', 'tablet')")
        .execute(&pool)
        .await;
    assert!(
        dup.is_err(),
        "partial unique index must block duplicate resposta_unica"
    );

    // In media_equipe (etapa 1), both u1 and u2 of g1 can submit
    for (rid, uid) in [("r3", "u1"), ("r4", "u2")] {
        sqlx::query("INSERT INTO respostas (id, sessao_id, etapa_idx, questao_id, usuario_id, grupo_id, modo_submissao, payload_resposta, ordem_apresentada, tempo_resposta_ms, respondido_em, origin_node) VALUES (?, 's1', 1, 'q2', ?, 'g1', 'media_equipe', '{}', '[]', 1500, '2026-12-10T00:00:03Z', 'tablet')")
            .bind(rid)
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
    }

    let row = sqlx::query("SELECT COUNT(*) AS cnt FROM respostas")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.get::<i64, _>("cnt"), 3);

    pool.close().await;
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}
