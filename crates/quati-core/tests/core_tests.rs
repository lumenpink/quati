use quati_core::{
    calcular_media_equipe, calcular_pontos, new_uuid_v7, resolve_scoring_config, transicionar_fase,
    CoreError, FaseSala, ScoringOverrides, TransicaoSala,
};

#[test]
fn test_state_machine_transitions() {
    let f = transicionar_fase(FaseSala::Aguardando, TransicaoSala::AtivarSlide).unwrap();
    assert_eq!(f, FaseSala::SlideAtivo);

    let f = transicionar_fase(f, TransicaoSala::AbrirQuestao).unwrap();
    assert_eq!(f, FaseSala::QuestaoAberta);

    // Cannot jump directly to SlideAtivo while QuestaoAberta
    assert!(matches!(
        transicionar_fase(f, TransicaoSala::AtivarSlide).unwrap_err(),
        CoreError::InvalidTransition { .. }
    ));

    let f = transicionar_fase(f, TransicaoSala::EncerrarQuestao).unwrap();
    assert_eq!(f, FaseSala::QuestaoEncerrada);

    let f = transicionar_fase(f, TransicaoSala::EncerrarSessao).unwrap();
    assert_eq!(f, FaseSala::Encerrada);
}

#[test]
fn test_scoring_precedence_speed_bonus_late_and_team_average() {
    let sessao = ScoringOverrides {
        pontos: Some(500),
        bonus_velocidade: Some(true),
        piso_percentual_tempo: Some(40),
        tempo_segundos: Some(30),
    };
    let questao = ScoringOverrides {
        pontos: Some(1000),
        ..Default::default()
    };

    let cfg = resolve_scoring_config(questao, sessao);
    assert_eq!(cfg.pontos, 1000);
    assert_eq!(cfg.piso_percentual_tempo, 40);
    assert_eq!(cfg.tempo_segundos, 30);

    // Instant answer -> 1000
    assert_eq!(calcular_pontos(Some(true), false, 0, &cfg), 1000);
    // Half time (15s / 30s) -> 0.4 + 0.6 * 0.5 = 0.7 -> 700
    assert_eq!(calcular_pontos(Some(true), false, 15_000, &cfg), 700);
    // Late answer -> floor 40% -> 400
    assert_eq!(calcular_pontos(Some(true), true, 1_000, &cfg), 400);
    // Wrong or poll -> 0
    assert_eq!(calcular_pontos(Some(false), false, 1_000, &cfg), 0);
    assert_eq!(calcular_pontos(None, false, 1_000, &cfg), 0);

    // Team average with 4 present members where only 2 answered
    assert_eq!(calcular_media_equipe(&[800, 600], 4), 350);
    assert_eq!(new_uuid_v7().len(), 36);
}
