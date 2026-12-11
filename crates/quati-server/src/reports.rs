use crate::auth::DocenteUser;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::{Json, Response};
use serde_json::{json, Value};
use sqlx::Row;
use std::collections::BTreeMap;

/// `GET /api/sessao/{id}/relatorios/notas.csv` (Exclusivo docente)
pub async fn relatorio_notas_csv_handler(
    DocenteUser(_docente): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let rows = sqlx::query(
        r#"
        SELECT
            u.id AS usuario_id,
            u.username,
            u.nome_exibicao,
            COALESCE(g.nome, '') AS grupo_nome,
            r.etapa_idx,
            r.questao_id,
            r.correta,
            r.pontos_obtidos,
            r.tardia,
            r.tempo_resposta_ms
        FROM respostas r
        JOIN usuarios u ON u.id = r.usuario_id
        LEFT JOIN sessao_grupos g ON g.id = r.grupo_id
        WHERE r.sessao_id = ?
        ORDER BY r.etapa_idx ASC, u.nome_exibicao ASC
        "#,
    )
    .bind(&sessao_id)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    let mut csv = String::from(
        "usuario_id;username;nome_exibicao;grupo;etapa_idx;questao_id;correta;pontos_obtidos;tardia;tempo_resposta_ms\n",
    );
    for r in rows {
        let correta_str = match r.get::<Option<i64>, _>("correta") {
            Some(1) => "true",
            Some(0) => "false",
            _ => "enquete",
        };
        csv.push_str(&format!(
            "{};{};{};{};{};{};{};{};{};{}\n",
            r.get::<String, _>("usuario_id"),
            r.get::<String, _>("username"),
            r.get::<String, _>("nome_exibicao"),
            r.get::<String, _>("grupo_nome"),
            r.get::<i64, _>("etapa_idx"),
            r.get::<String, _>("questao_id"),
            correta_str,
            r.get::<i64, _>("pontos_obtidos"),
            r.get::<i64, _>("tardia") != 0,
            r.get::<i64, _>("tempo_resposta_ms"),
        ));
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            CONTENT_DISPOSITION,
            "attachment; filename=\"relatorio_notas.csv\"",
        )
        .body(Body::from(csv))
        .map_err(internal_str_err)
}

/// `GET /api/sessao/{id}/relatorios/diagnostico.md` (Exclusivo docente)
pub async fn diagnostico_questoes_md_handler(
    DocenteUser(_docente): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
) -> Result<Response, (StatusCode, Json<Value>)> {
    let titulo: String = sqlx::query_scalar("SELECT titulo FROM sessoes WHERE id = ?")
        .bind(&sessao_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Sessão não encontrada" })),
            )
        })?;

    let rows = sqlx::query(
        r#"
        SELECT etapa_idx, questao_id, correta, payload_resposta
        FROM respostas
        WHERE sessao_id = ?
        ORDER BY etapa_idx ASC
        "#,
    )
    .bind(&sessao_id)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    struct Stat {
        questao_id: String,
        total: usize,
        acertos: usize,
        avaliadas: usize,
        distribuicao: BTreeMap<String, usize>,
    }

    let mut by_etapa: BTreeMap<i64, Stat> = BTreeMap::new();
    for r in rows {
        let etapa = r.get::<i64, _>("etapa_idx");
        let qid: String = r.get("questao_id");
        let correta: Option<i64> = r.get("correta");
        let payload_raw: String = r.get("payload_resposta");

        let entry = by_etapa.entry(etapa).or_insert_with(|| Stat {
            questao_id: qid,
            total: 0,
            acertos: 0,
            avaliadas: 0,
            distribuicao: BTreeMap::new(),
        });
        entry.total += 1;
        if let Some(c) = correta {
            entry.avaliadas += 1;
            if c != 0 {
                entry.acertos += 1;
            }
        }
        *entry.distribuicao.entry(payload_raw).or_insert(0) += 1;
    }

    let mut md = format!("# Diagnóstico de Questões — {titulo}\n\n");
    if by_etapa.is_empty() {
        md.push_str("_Nenhuma resposta registrada nesta sessão._\n");
    } else {
        for (etapa, st) in by_etapa {
            let pct = if st.avaliadas > 0 {
                (st.acertos as f64 / st.avaliadas as f64) * 100.0
            } else {
                0.0
            };
            md.push_str(&format!(
                "## Etapa {} — `{}`\n- Total de respostas: {}\n- Acerto: {}/{} ({:.1}%)\n- Distribuição:\n",
                etapa + 1,
                st.questao_id,
                st.total,
                st.acertos,
                st.avaliadas,
                pct
            ));
            for (key, cnt) in st.distribuicao {
                md.push_str(&format!("  - `{key}`: {cnt}\n"));
            }
            md.push('\n');
        }
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(
            CONTENT_DISPOSITION,
            "attachment; filename=\"diagnostico_questoes.md\"",
        )
        .body(Body::from(md))
        .map_err(internal_str_err)
}

fn internal_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}

fn internal_str_err(e: impl ToString) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "erro": e.to_string() })),
    )
}
