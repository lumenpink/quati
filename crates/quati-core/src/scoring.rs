use serde::{Deserialize, Serialize};

/// Effective scoring configuration after applying `Questão > Sessão > Padrão`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoringConfig {
    pub pontos: u32,
    pub bonus_velocidade: bool,
    pub piso_percentual_tempo: u8,
    pub tempo_segundos: u32,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            pontos: 1000,
            bonus_velocidade: true,
            piso_percentual_tempo: 50,
            tempo_segundos: 45,
        }
    }
}

/// Optional overrides at session or question level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoringOverrides {
    pub pontos: Option<u32>,
    pub bonus_velocidade: Option<bool>,
    pub piso_percentual_tempo: Option<u8>,
    pub tempo_segundos: Option<u32>,
}

/// Resolves scoring rules with strict precedence: `Questão > Sessão > Padrão`.
pub fn resolve_scoring_config(
    questao: ScoringOverrides,
    sessao: ScoringOverrides,
) -> ScoringConfig {
    let def = ScoringConfig::default();
    ScoringConfig {
        pontos: questao.pontos.or(sessao.pontos).unwrap_or(def.pontos),
        bonus_velocidade: questao
            .bonus_velocidade
            .or(sessao.bonus_velocidade)
            .unwrap_or(def.bonus_velocidade),
        piso_percentual_tempo: questao
            .piso_percentual_tempo
            .or(sessao.piso_percentual_tempo)
            .unwrap_or(def.piso_percentual_tempo)
            .min(100),
        tempo_segundos: questao
            .tempo_segundos
            .or(sessao.tempo_segundos)
            .unwrap_or(def.tempo_segundos)
            .max(1),
    }
}

/// Computes deterministic points for a submission according to `SPEC-003`.
pub fn calcular_pontos(
    correta: Option<bool>,
    tardia: bool,
    tempo_resposta_ms: u64,
    cfg: &ScoringConfig,
) -> u32 {
    if correta != Some(true) {
        return 0;
    }

    let piso = f64::from(cfg.piso_percentual_tempo) / 100.0;
    if tardia {
        return (f64::from(cfg.pontos) * piso).round() as u32;
    }

    if !cfg.bonus_velocidade {
        return cfg.pontos;
    }

    let limite_ms = f64::from(cfg.tempo_segundos) * 1000.0;
    let proporcao_restante = (1.0 - (tempo_resposta_ms as f64 / limite_ms)).max(0.0);
    let fator = piso + (1.0 - piso) * proporcao_restante;
    (f64::from(cfg.pontos) * fator).round() as u32
}

/// Computes `media_equipe` score divided by total group members present in `sessao_presenca`.
pub fn calcular_media_equipe(pontuacoes_individuais: &[u32], presentes_no_grupo: usize) -> u32 {
    if presentes_no_grupo == 0 {
        return 0;
    }
    let soma: u64 = pontuacoes_individuais.iter().map(|&p| u64::from(p)).sum();
    (soma as f64 / presentes_no_grupo as f64).round() as u32
}
