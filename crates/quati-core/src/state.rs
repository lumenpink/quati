use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug, PartialEq, Eq)]
pub enum CoreError {
    #[error("Invalid state transition from {from:?} on event {event:?}")]
    InvalidTransition { from: FaseSala, event: String },

    #[error("Invalid scoring configuration: {0}")]
    InvalidScoringConfig(String),
}

/// Sala phase persisted in SQLite (`sessoes.fase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaseSala {
    Aguardando,
    SlideAtivo,
    QuestaoAberta,
    QuestaoEncerrada,
    Encerrada,
}

impl FaseSala {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Aguardando => "aguardando",
            Self::SlideAtivo => "slide_ativo",
            Self::QuestaoAberta => "questao_aberta",
            Self::QuestaoEncerrada => "questao_encerrada",
            Self::Encerrada => "encerrada",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "aguardando" => Some(Self::Aguardando),
            "slide_ativo" => Some(Self::SlideAtivo),
            "questao_aberta" => Some(Self::QuestaoAberta),
            "questao_encerrada" => Some(Self::QuestaoEncerrada),
            "encerrada" => Some(Self::Encerrada),
            _ => None,
        }
    }
}

/// State transitions triggered by the teacher (`/controle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransicaoSala {
    AtivarSlide,
    AbrirQuestao,
    EncerrarQuestao,
    EncerrarSessao,
}

/// Pure deterministic state machine for classroom phases.
pub fn transicionar_fase(atual: FaseSala, transicao: TransicaoSala) -> Result<FaseSala, CoreError> {
    if atual == FaseSala::Encerrada {
        return Err(CoreError::InvalidTransition {
            from: atual,
            event: format!("{transicao:?}"),
        });
    }

    match transicao {
        TransicaoSala::AtivarSlide => match atual {
            FaseSala::Aguardando | FaseSala::SlideAtivo | FaseSala::QuestaoEncerrada => {
                Ok(FaseSala::SlideAtivo)
            }
            FaseSala::QuestaoAberta | FaseSala::Encerrada => Err(CoreError::InvalidTransition {
                from: atual,
                event: "AtivarSlide".to_string(),
            }),
        },
        TransicaoSala::AbrirQuestao => match atual {
            FaseSala::Aguardando | FaseSala::SlideAtivo | FaseSala::QuestaoEncerrada => {
                Ok(FaseSala::QuestaoAberta)
            }
            FaseSala::QuestaoAberta | FaseSala::Encerrada => Err(CoreError::InvalidTransition {
                from: atual,
                event: "AbrirQuestao".to_string(),
            }),
        },
        TransicaoSala::EncerrarQuestao => match atual {
            FaseSala::QuestaoAberta => Ok(FaseSala::QuestaoEncerrada),
            _ => Err(CoreError::InvalidTransition {
                from: atual,
                event: "EncerrarQuestao".to_string(),
            }),
        },
        TransicaoSala::EncerrarSessao => Ok(FaseSala::Encerrada),
    }
}
