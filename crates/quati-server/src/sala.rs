use crate::auth::{AuthUser, DocenteUser};
use crate::state::{AppState, EtapaCarregada};
use crate::sync::enfileirar_sessao_outbox;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Json;
use chrono::{DateTime, Utc};
use joaju_quiz::{
    apresentar_itens_ordenacao, apresentar_opcoes, avaliar_resposta, QuestionSpec,
    RespostaSubmetida,
};
use quati_core::{
    calcular_pontos, new_uuid_v7, resolve_scoring_config, transicionar_fase, FaseSala,
    ScoringOverrides, TransicaoSala,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

#[derive(Debug, Deserialize)]
pub struct EntrarGrupoRequest {
    pub grupo_id: String,
}

#[derive(Debug, Deserialize)]
pub struct ResponderRequest {
    pub etapa_idx: usize,
    #[serde(default)]
    pub tardia: bool,
    pub resposta: RespostaSubmetida,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "acao", rename_all = "snake_case")]
pub enum ControleAcao {
    AvancarSlide,
    VoltarSlide,
    IrEtapa {
        etapa_idx: usize,
    },
    AbrirQuestao,
    EncerrarQuestao,
    EncerrarSessao,
    CriarGrupo {
        nome: String,
    },
    MoverAluno {
        usuario_id: String,
        grupo_id: String,
    },
    RemoverAlunoGrupo {
        usuario_id: String,
    },
    DefinirLider {
        grupo_id: String,
        usuario_id: String,
    },
    SortearGrupos,
    TravarGrupos {
        travado: bool,
    },
}

/// `POST /api/sessao/{id}/grupo/entrar`
pub async fn entrar_grupo_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
    Json(req): Json<EntrarGrupoRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sessao = fetch_sessao_row(&state.pool, &sessao_id).await?;
    let turma_id: String = sessao.get("turma_id");
    ensure_student_in_turma(&state.pool, &turma_id, &auth.usuario_id).await?;

    let formacao: String = sessao.get("formacao_grupos");
    if formacao != "aluno" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "erro": "Grupos são gerenciados pela docente nesta sessão" })),
        ));
    }

    let grupo = sqlx::query("SELECT id, travado FROM sessao_grupos WHERE id = ? AND sessao_id = ?")
        .bind(&req.grupo_id)
        .bind(&sessao_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Grupo não encontrado nesta sessão" })),
            )
        })?;

    if grupo.get::<i64, _>("travado") != 0 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "erro": "Grupo travado pela docente" })),
        ));
    }

    let max_por_grupo: i64 = sessao.get("max_por_grupo");
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessao_grupo_membros WHERE grupo_id = ?")
            .bind(&req.grupo_id)
            .fetch_one(&state.pool)
            .await
            .map_err(internal_err)?;

    if count >= max_por_grupo {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "erro": "Grupo atingiu o limite máximo de integrantes" })),
        ));
    }

    let now = Utc::now().to_rfc3339();
    // Remove student from any previous group in this session first
    sqlx::query(
        "DELETE FROM sessao_grupo_membros WHERE usuario_id = ? AND grupo_id IN (SELECT id FROM sessao_grupos WHERE sessao_id = ?)",
    )
    .bind(&auth.usuario_id)
    .bind(&sessao_id)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    let is_first_lider = i64::from(count == 0);
    sqlx::query(
        "INSERT INTO sessao_grupo_membros (grupo_id, usuario_id, lider, updated_at) VALUES (?, ?, ?, ?)",
    )
    .bind(&req.grupo_id)
    .bind(&auth.usuario_id)
    .bind(is_first_lider)
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(internal_err)?;

    broadcast_grupos(&state, &sessao_id).await?;
    Ok(Json(json!({ "ok": true, "grupo_id": req.grupo_id })))
}

/// `POST /api/sessao/{id}/controle` (Exclusivo docente: fluxo da aula + gestão total de grupos/líder)
pub async fn controle_handler(
    DocenteUser(_docente): DocenteUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
    Json(acao): Json<ControleAcao>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sessao = fetch_sessao_row(&state.pool, &sessao_id).await?;
    let turma_id: String = sessao.get("turma_id");
    let now = Utc::now().to_rfc3339();

    match acao {
        ControleAcao::CriarGrupo { nome } => {
            let gid = new_uuid_v7();
            sqlx::query(
                "INSERT INTO sessao_grupos (id, sessao_id, nome, travado, updated_at) VALUES (?, ?, ?, 0, ?)",
            )
            .bind(&gid)
            .bind(&sessao_id)
            .bind(nome.trim())
            .bind(&now)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;
            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true, "grupo_id": gid })))
        }
        ControleAcao::MoverAluno {
            usuario_id,
            grupo_id,
        } => {
            ensure_student_in_turma(&state.pool, &turma_id, &usuario_id).await?;
            ensure_grupo_in_sessao(&state.pool, &sessao_id, &grupo_id).await?;

            sqlx::query(
                "DELETE FROM sessao_grupo_membros WHERE usuario_id = ? AND grupo_id IN (SELECT id FROM sessao_grupos WHERE sessao_id = ?)",
            )
            .bind(&usuario_id)
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;

            sqlx::query(
                "INSERT INTO sessao_grupo_membros (grupo_id, usuario_id, lider, updated_at) VALUES (?, ?, 0, ?)",
            )
            .bind(&grupo_id)
            .bind(&usuario_id)
            .bind(&now)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;

            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true })))
        }
        ControleAcao::RemoverAlunoGrupo { usuario_id } => {
            sqlx::query(
                "DELETE FROM sessao_grupo_membros WHERE usuario_id = ? AND grupo_id IN (SELECT id FROM sessao_grupos WHERE sessao_id = ?)",
            )
            .bind(&usuario_id)
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;
            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true })))
        }
        ControleAcao::DefinirLider {
            grupo_id,
            usuario_id,
        } => {
            ensure_grupo_in_sessao(&state.pool, &sessao_id, &grupo_id).await?;
            sqlx::query(
                "UPDATE sessao_grupo_membros SET lider = 0, updated_at = ? WHERE grupo_id = ?",
            )
            .bind(&now)
            .bind(&grupo_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;
            let res = sqlx::query(
                "UPDATE sessao_grupo_membros SET lider = 1, updated_at = ? WHERE grupo_id = ? AND usuario_id = ?",
            )
            .bind(&now)
            .bind(&grupo_id)
            .bind(&usuario_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;
            if res.rows_affected() == 0 {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "erro": "Estudante não está neste grupo" })),
                ));
            }
            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true })))
        }
        ControleAcao::TravarGrupos { travado } => {
            sqlx::query("UPDATE sessao_grupos SET travado = ?, updated_at = ? WHERE sessao_id = ?")
                .bind(i64::from(travado))
                .bind(&now)
                .bind(&sessao_id)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;
            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true })))
        }
        ControleAcao::SortearGrupos => {
            let max_por_grupo = (sessao.get::<i64, _>("max_por_grupo").max(1)) as usize;
            let membros: Vec<String> = sqlx::query_scalar(
                "SELECT usuario_id FROM turma_membros tm JOIN usuarios u ON u.id = tm.usuario_id WHERE tm.turma_id = ? AND tm.deleted_at IS NULL AND u.papel = 'estudante' AND u.ativo = 1",
            )
            .bind(&turma_id)
            .fetch_all(&state.pool)
            .await
            .map_err(internal_err)?;

            sqlx::query(
                "DELETE FROM sessao_grupo_membros WHERE grupo_id IN (SELECT id FROM sessao_grupos WHERE sessao_id = ?)",
            )
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;
            sqlx::query("DELETE FROM sessao_grupos WHERE sessao_id = ?")
                .bind(&sessao_id)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;

            for (g_idx, chunk) in membros.chunks(max_por_grupo).enumerate() {
                let gid = new_uuid_v7();
                let gname = format!("Equipe {}", g_idx + 1);
                sqlx::query(
                    "INSERT INTO sessao_grupos (id, sessao_id, nome, travado, updated_at) VALUES (?, ?, ?, 0, ?)",
                )
                .bind(&gid)
                .bind(&sessao_id)
                .bind(&gname)
                .bind(&now)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;

                for (m_idx, uid) in chunk.iter().enumerate() {
                    sqlx::query(
                        "INSERT INTO sessao_grupo_membros (grupo_id, usuario_id, lider, updated_at) VALUES (?, ?, ?, ?)",
                    )
                    .bind(&gid)
                    .bind(uid)
                    .bind(i64::from(m_idx == 0))
                    .bind(&now)
                    .execute(&state.pool)
                    .await
                    .map_err(internal_err)?;
                }
            }
            broadcast_grupos(&state, &sessao_id).await?;
            Ok(Json(json!({ "ok": true })))
        }
        ControleAcao::AvancarSlide | ControleAcao::VoltarSlide | ControleAcao::IrEtapa { .. } => {
            let fase_atual =
                FaseSala::from_db_str(sessao.get("fase")).unwrap_or(FaseSala::Aguardando);
            let nova_fase = transicionar_fase(fase_atual, TransicaoSala::AtivarSlide)
                .map_err(|e| (StatusCode::CONFLICT, Json(json!({ "erro": e.to_string() }))))?;

            let mut etapa_idx = sessao.get::<i64, _>("etapa_atual_idx");
            let mut slide_idx = sessao.get::<i64, _>("slide_atual_idx");
            match acao {
                ControleAcao::AvancarSlide => slide_idx += 1,
                ControleAcao::VoltarSlide => slide_idx = (slide_idx - 1).max(0),
                ControleAcao::IrEtapa { etapa_idx: target } => {
                    etapa_idx = target as i64;
                    slide_idx = 0;
                }
                _ => {}
            }

            sqlx::query(
                "UPDATE sessoes SET status = 'em_andamento', fase = ?, etapa_atual_idx = ?, slide_atual_idx = ?, updated_at = ? WHERE id = ?",
            )
            .bind(nova_fase.as_str())
            .bind(etapa_idx)
            .bind(slide_idx)
            .bind(&now)
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;

            let (slide_html, total_slides, notas_docente) = {
                let sessions = state.sessions.read().await;
                if let Some(rt) = sessions.get(&sessao_id) {
                    if let Some(EtapaCarregada::Slides { slides }) =
                        rt.etapas.get(etapa_idx as usize)
                    {
                        let idx = (slide_idx as usize).min(slides.len().saturating_sub(1));
                        if let Some(s) = slides.get(idx) {
                            (s.html.clone(), slides.len(), s.speaker_notes.clone())
                        } else {
                            (String::new(), 0, None)
                        }
                    } else {
                        (String::new(), 0, None)
                    }
                } else {
                    (String::new(), 0, None)
                }
            };

            let est_payload = json!({
                "etapa_idx": etapa_idx,
                "slide_idx": slide_idx,
                "total_slides": total_slides,
                "html": slide_html
            });
            let doc_payload = notas_docente.map(|notes| {
                json!({
                    "etapa_idx": etapa_idx,
                    "slide_idx": slide_idx,
                    "total_slides": total_slides,
                    "html": slide_html,
                    "notas_docente": notes
                })
            });
            state.publish_sse(&sessao_id, "slide_exibido", est_payload, doc_payload);

            Ok(Json(
                json!({ "ok": true, "fase": nova_fase.as_str(), "etapa_idx": etapa_idx, "slide_idx": slide_idx }),
            ))
        }
        ControleAcao::AbrirQuestao => {
            let fase_atual =
                FaseSala::from_db_str(sessao.get("fase")).unwrap_or(FaseSala::Aguardando);
            let nova_fase = transicionar_fase(fase_atual, TransicaoSala::AbrirQuestao)
                .map_err(|e| (StatusCode::CONFLICT, Json(json!({ "erro": e.to_string() }))))?;

            let etapa_idx = sessao.get::<i64, _>("etapa_atual_idx") as usize;
            let tempo_padrao = sessao.get::<i64, _>("tempo_segundos_padrao") as u32;
            let (tempo_segundos, q_payload) = {
                let sessions = state.sessions.read().await;
                match sessions
                    .get(&sessao_id)
                    .and_then(|rt| rt.etapas.get(etapa_idx).map(|e| (rt.seed_sessao, e)))
                {
                    Some((
                        seed,
                        EtapaCarregada::Questao {
                            questao,
                            enunciado_html,
                            opcoes_html,
                            ..
                        },
                    )) => {
                        let ts = questao.tempo_segundos.unwrap_or(tempo_padrao);
                        let opcoes_json: Vec<Value> = match &questao.spec {
                            QuestionSpec::MultiplaEscolha { alternativas }
                            | QuestionSpec::MultiplaSelecao { alternativas }
                            | QuestionSpec::Enquete { alternativas } => {
                                apresentar_opcoes(alternativas, questao.embaralhar, seed)
                                    .into_iter()
                                    .map(|op| {
                                        let texto_html = opcoes_html
                                            .get(op.indice_canonico)
                                            .cloned()
                                            .unwrap_or_else(|| op.texto.clone());
                                        json!({
                                            "indice_canonico": op.indice_canonico,
                                            "indice_apresentado": op.indice_apresentado,
                                            "texto_html": texto_html,
                                            "imagem_url": op.imagem
                                        })
                                    })
                                    .collect()
                            }
                            QuestionSpec::Ordenacao { itens } => {
                                apresentar_itens_ordenacao(itens, questao.embaralhar, seed)
                                    .into_iter()
                                    .map(|op| {
                                        let texto_html = opcoes_html
                                            .get(op.indice_canonico)
                                            .cloned()
                                            .unwrap_or_else(|| op.texto.clone());
                                        json!({
                                            "indice_canonico": op.indice_canonico,
                                            "indice_apresentado": op.indice_apresentado,
                                            "texto_html": texto_html,
                                            "imagem_url": op.imagem
                                        })
                                    })
                                    .collect()
                            }
                            _ => Vec::new(),
                        };
                        (
                            ts,
                            Some(json!({
                                "etapa_idx": etapa_idx,
                                "questao_id": questao.id,
                                "tipo": questao.tipo,
                                "enunciado_html": enunciado_html,
                                "opcoes": opcoes_json,
                                "tempo_segundos": ts,
                                "tempo_restante_ms": i64::from(ts) * 1000
                            })),
                        )
                    }
                    _ => (tempo_padrao, None),
                }
            };
            let tempo_limite_ms = i64::from(tempo_segundos) * 1000;

            sqlx::query(
                "UPDATE sessoes SET status = 'em_andamento', fase = ?, questao_aberta_em = ?, tempo_limite_ms = ?, updated_at = ? WHERE id = ?",
            )
            .bind(nova_fase.as_str())
            .bind(&now)
            .bind(tempo_limite_ms)
            .bind(&now)
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;

            let payload = q_payload.unwrap_or_else(|| {
                json!({
                    "etapa_idx": etapa_idx,
                    "tempo_segundos": tempo_segundos,
                    "tempo_restante_ms": tempo_limite_ms
                })
            });
            state.publish_sse(&sessao_id, "questao_aberta", payload, None);
            // #17: a abertura nunca é bloqueada pelo precache; a docente vê a
            // prontidão da turma e quem ficou para trás recebe a versão leve
            // no próprio aparelho (mídia pesada não cacheada é omitida).
            let precache = crate::precache::snapshot_prontidao(&state, &sessao_id).await;
            Ok(Json(
                json!({ "ok": true, "fase": nova_fase.as_str(), "precache": precache }),
            ))
        }
        ControleAcao::EncerrarQuestao => {
            let fase_atual =
                FaseSala::from_db_str(sessao.get("fase")).unwrap_or(FaseSala::Aguardando);
            let nova_fase = transicionar_fase(fase_atual, TransicaoSala::EncerrarQuestao)
                .map_err(|e| (StatusCode::CONFLICT, Json(json!({ "erro": e.to_string() }))))?;

            sqlx::query("UPDATE sessoes SET fase = ?, updated_at = ? WHERE id = ?")
                .bind(nova_fase.as_str())
                .bind(&now)
                .bind(&sessao_id)
                .execute(&state.pool)
                .await
                .map_err(internal_err)?;

            let etapa_idx = sessao.get::<i64, _>("etapa_atual_idx") as usize;
            let (questao_id, gabarito, explicacao_html) = {
                let sessions = state.sessions.read().await;
                match sessions
                    .get(&sessao_id)
                    .and_then(|rt| rt.etapas.get(etapa_idx))
                {
                    Some(EtapaCarregada::Questao {
                        questao,
                        explicacao_html,
                        ..
                    }) => {
                        let gab = match &questao.spec {
                            QuestionSpec::MultiplaEscolha { alternativas }
                            | QuestionSpec::MultiplaSelecao { alternativas } => {
                                let idxs: Vec<usize> = alternativas
                                    .iter()
                                    .filter(|a| a.correta)
                                    .map(|a| a.indice_canonico)
                                    .collect();
                                json!({ "indices_canonicos_corretos": idxs })
                            }
                            QuestionSpec::VerdadeiroFalso { correta } => {
                                json!({ "valor": correta })
                            }
                            QuestionSpec::Numerica {
                                valor, tolerancia, ..
                            } => {
                                json!({ "valor": valor, "tolerancia": tolerancia })
                            }
                            QuestionSpec::RespostaCurta { aceitas, .. } => {
                                json!({ "aceitas": aceitas })
                            }
                            _ => json!({}),
                        };
                        (questao.id.clone(), gab, explicacao_html.clone())
                    }
                    _ => (String::new(), json!({}), None),
                }
            };

            state.publish_sse(
                &sessao_id,
                "questao_encerrada",
                json!({
                    "etapa_idx": etapa_idx,
                    "questao_id": questao_id,
                    "gabarito": gabarito,
                    "explicacao_html": explicacao_html
                }),
                None,
            );
            Ok(Json(json!({ "ok": true, "fase": nova_fase.as_str() })))
        }
        ControleAcao::EncerrarSessao => {
            let fase_atual =
                FaseSala::from_db_str(sessao.get("fase")).unwrap_or(FaseSala::Aguardando);
            let nova_fase = transicionar_fase(fase_atual, TransicaoSala::EncerrarSessao)
                .map_err(|e| (StatusCode::CONFLICT, Json(json!({ "erro": e.to_string() }))))?;

            sqlx::query(
                "UPDATE sessoes SET status = 'encerrada', fase = ?, encerrada_em = ?, updated_at = ? WHERE id = ?",
            )
            .bind(nova_fase.as_str())
            .bind(&now)
            .bind(&now)
            .bind(&sessao_id)
            .execute(&state.pool)
            .await
            .map_err(internal_err)?;

            enfileirar_sessao_outbox(&state.pool, &sessao_id)
                .await
                .map_err(internal_err)?;

            state.publish_sse(
                &sessao_id,
                "sessao_encerrada",
                json!({ "sessao_id": sessao_id }),
                None,
            );
            Ok(Json(json!({ "ok": true, "fase": nova_fase.as_str() })))
        }
    }
}

/// `POST /api/sessao/{id}/responder` — Fail-fast type validation + deterministic grading + group concurrency lock.
pub async fn responder_handler(
    auth: AuthUser,
    Path(sessao_id): Path<String>,
    State(state): State<AppState>,
    Json(req): Json<ResponderRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let sessao = fetch_sessao_row(&state.pool, &sessao_id).await?;
    let turma_id: String = sessao.get("turma_id");
    ensure_student_in_turma(&state.pool, &turma_id, &auth.usuario_id).await?;

    let fase_atual = FaseSala::from_db_str(sessao.get("fase")).unwrap_or(FaseSala::Aguardando);
    let etapa_atual = sessao.get::<i64, _>("etapa_atual_idx") as usize;

    if req.tardia {
        if sessao.get::<i64, _>("permitir_recuperacao_atraso") == 0 {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "erro": "Recuperação de atraso desabilitada" })),
            ));
        }
        if req.etapa_idx >= etapa_atual && fase_atual != FaseSala::QuestaoEncerrada {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({ "erro": "Etapa ainda não encerrada para resposta tardia" })),
            ));
        }
        if sessao.get::<i64, _>("liberar_atraso_com_gabarito_exibido") == 0
            && req.etapa_idx <= etapa_atual
            && fase_atual == FaseSala::QuestaoEncerrada
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "erro": "Gabarito já exibido; resposta tardia bloqueada" })),
            ));
        }
    } else if fase_atual != FaseSala::QuestaoAberta || req.etapa_idx != etapa_atual {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "erro": "Esta questão não está aberta no momento" })),
        ));
    }

    let questao = {
        let sessions = state.sessions.read().await;
        let rt = sessions.get(&sessao_id).ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({ "erro": "Roteiro da sessão não carregado" })),
            )
        })?;
        match rt.etapas.get(req.etapa_idx) {
            Some(EtapaCarregada::Questao { questao, .. }) => questao.clone(),
            _ => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "erro": "Etapa informada não é uma questão" })),
                ))
            }
        }
    };

    // Fail-fast type & payload validation via joaju-quiz
    let aval = avaliar_resposta(&questao, &req.resposta).map_err(|e| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "erro": e.to_string() })),
        )
    })?;

    let modo_participacao: String = sessao.get("modo_participacao");
    let dinamica_grupo: String = sessao.get("dinamica_grupo");
    let submissao_unica_por: String = sessao.get("submissao_unica_por");

    let (grupo_id, modo_submissao) = if modo_participacao == "grupo" {
        let g_row = sqlx::query(
            r#"
            SELECT g.id, m.lider
            FROM sessao_grupo_membros m
            JOIN sessao_grupos g ON g.id = m.grupo_id
            WHERE g.sessao_id = ? AND m.usuario_id = ?
            "#,
        )
        .bind(&sessao_id)
        .bind(&auth.usuario_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(internal_err)?
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({ "erro": "Estudante não pertence a nenhum grupo nesta sessão" })),
            )
        })?;

        let gid: String = g_row.get("id");
        let is_lider = g_row.get::<i64, _>("lider") != 0;

        if dinamica_grupo == "resposta_unica" && submissao_unica_por == "lider" && !is_lider {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "erro": "Apenas o líder do grupo pode enviar a resposta" })),
            ));
        }
        (Some(gid), dinamica_grupo)
    } else {
        (None, "individual".to_string())
    };

    let now = Utc::now();
    let aberta_ms = sessao
        .get::<Option<String>, _>("questao_aberta_em")
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let tempo_resposta_ms = aberta_ms
        .map(|start| (now - start).num_milliseconds().max(0) as u64)
        .unwrap_or(0);

    let cfg = resolve_scoring_config(
        ScoringOverrides {
            pontos: questao.pontos,
            bonus_velocidade: questao.bonus_velocidade,
            piso_percentual_tempo: questao.piso_percentual_tempo,
            tempo_segundos: questao.tempo_segundos,
        },
        ScoringOverrides {
            pontos: None,
            bonus_velocidade: Some(sessao.get::<i64, _>("bonus_velocidade") != 0),
            piso_percentual_tempo: Some(sessao.get::<i64, _>("piso_percentual_tempo") as u8),
            tempo_segundos: Some(sessao.get::<i64, _>("tempo_segundos_padrao") as u32),
        },
    );

    let pontos = calcular_pontos(aval.correta, req.tardia, tempo_resposta_ms, &cfg);
    let resposta_id = new_uuid_v7();
    let payload_json = serde_json::to_string(&req.resposta).map_err(internal_str_err)?;
    let correta_db: Option<i64> = aval.correta.map(i64::from);

    let insert_res = sqlx::query(
        r#"
        INSERT INTO respostas (
            id, sessao_id, etapa_idx, questao_id, usuario_id, grupo_id,
            modo_submissao, payload_resposta, ordem_apresentada, tardia,
            correta, pontos_obtidos, tempo_resposta_ms, respondido_em, origin_node
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, '[]', ?, ?, ?, ?, ?, 'local')
        "#,
    )
    .bind(&resposta_id)
    .bind(&sessao_id)
    .bind(req.etapa_idx as i64)
    .bind(&questao.id)
    .bind(&auth.usuario_id)
    .bind(&grupo_id)
    .bind(&modo_submissao)
    .bind(&payload_json)
    .bind(i64::from(req.tardia))
    .bind(correta_db)
    .bind(i64::from(pontos))
    .bind(tempo_resposta_ms as i64)
    .bind(now.to_rfc3339())
    .execute(&state.pool)
    .await;

    if let Err(err) = insert_res {
        let msg = err.to_string();
        if msg.contains("UNIQUE constraint failed") {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({ "erro": "Resposta já registrada para esta etapa/grupo" })),
            ));
        }
        return Err(internal_err(err));
    }

    let total_respostas: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM respostas WHERE sessao_id = ? AND etapa_idx = ?")
            .bind(&sessao_id)
            .bind(req.etapa_idx as i64)
            .fetch_one(&state.pool)
            .await
            .unwrap_or(0);

    state.publish_sse(
        &sessao_id,
        "contagem_respostas",
        json!({ "etapa_idx": req.etapa_idx, "total_recebidas": total_respostas }),
        None,
    );

    Ok(Json(json!({
        "aceita": true,
        "registrado_em_ms": now.timestamp_millis(),
        "pontos_obtidos": pontos
    })))
}

async fn fetch_sessao_row(
    pool: &SqlitePool,
    sessao_id: &str,
) -> Result<sqlx::sqlite::SqliteRow, (StatusCode, Json<Value>)> {
    sqlx::query("SELECT * FROM sessoes WHERE id = ?")
        .bind(sessao_id)
        .fetch_optional(pool)
        .await
        .map_err(internal_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "erro": "Sessão não encontrada" })),
            )
        })
}

async fn ensure_student_in_turma(
    pool: &SqlitePool,
    turma_id: &str,
    usuario_id: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let found: Option<String> = sqlx::query_scalar(
        "SELECT usuario_id FROM turma_membros WHERE turma_id = ? AND usuario_id = ? AND deleted_at IS NULL",
    )
    .bind(turma_id)
    .bind(usuario_id)
    .fetch_optional(pool)
    .await
    .map_err(internal_err)?;

    if found.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "erro": "Estudante não pertence à turma desta sessão" })),
        ));
    }
    Ok(())
}

async fn ensure_grupo_in_sessao(
    pool: &SqlitePool,
    sessao_id: &str,
    grupo_id: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM sessao_grupos WHERE id = ? AND sessao_id = ?")
            .bind(grupo_id)
            .bind(sessao_id)
            .fetch_optional(pool)
            .await
            .map_err(internal_err)?;
    if found.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "erro": "Grupo não pertence a esta sessão" })),
        ));
    }
    Ok(())
}

async fn broadcast_grupos(
    state: &AppState,
    sessao_id: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let grupos = sqlx::query(
        "SELECT id, nome, travado FROM sessao_grupos WHERE sessao_id = ? ORDER BY nome",
    )
    .bind(sessao_id)
    .fetch_all(&state.pool)
    .await
    .map_err(internal_err)?;

    let mut list = Vec::with_capacity(grupos.len());
    for g in grupos {
        let gid: String = g.get("id");
        let membros =
            sqlx::query("SELECT usuario_id, lider FROM sessao_grupo_membros WHERE grupo_id = ?")
                .bind(&gid)
                .fetch_all(&state.pool)
                .await
                .map_err(internal_err)?;

        let m_json: Vec<Value> = membros
            .into_iter()
            .map(|m| {
                json!({
                    "usuario_id": m.get::<String, _>("usuario_id"),
                    "lider": m.get::<i64, _>("lider") != 0
                })
            })
            .collect();

        list.push(json!({
            "id": gid,
            "nome": g.get::<String, _>("nome"),
            "travado": g.get::<i64, _>("travado") != 0,
            "membros": m_json
        }));
    }

    state.publish_sse(
        sessao_id,
        "grupos_atualizados",
        json!({ "grupos": list }),
        None,
    );
    Ok(())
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
