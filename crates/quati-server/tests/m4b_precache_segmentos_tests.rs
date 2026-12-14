//! #19 — Manifesto segmentado do precache: segmentos com sha-256 próprio,
//! retomada entre "recarregamentos" buscando só os segmentos faltantes e
//! segmento adulterado detectado pelo hash e re-baixado isoladamente.
//!
//! Os testes replicam em Rust o algoritmo do cliente web (#19): inventariar
//! o cache por segmento, conferir o hash de cada um e buscar via Range só o
//! que falta ou não confere. O "cache" aqui é um mapa chave→bytes e o
//! "recarregamento" é uma nova passada de sincronização sobre o mesmo mapa.

use chrono::Utc;
use quati_db::connect_and_migrate;
use quati_server::app_router_with_state;
use quati_server::pbkdf2_auth::hash_password_phc;
use quati_server::state::AppState;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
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

/// Cache simulado do cliente: chave de segmento → bytes conferidos.
type CacheSim = HashMap<String, Vec<u8>>;

fn chave_seg(url: &str, indice: u64) -> String {
    format!("{url}#seg={indice}")
}

async fn buscar_faixa(addr: SocketAddr, cookie: &str, url: &str, inicio: u64, fim: u64) -> Vec<u8> {
    let (st, _, body) = http_req(
        addr,
        "GET",
        url,
        Some(cookie),
        Some(&format!("Range: bytes={inicio}-{fim}")),
        None,
    )
    .await;
    assert_eq!(st, 206, "Range {inicio}-{fim} de {url}");
    assert_eq!(body.len() as u64, fim - inicio + 1);
    body
}

/// Uma passada do cliente de precache sobre um asset segmentado: confere o
/// que já está no cache e busca só segmentos faltantes ou adulterados.
/// `max_buscas` simula a interrupção (página fechada/recarregada no meio).
/// Devolve as faixas (inicio, fim) efetivamente buscadas nesta passada.
async fn sincronizar_asset(
    addr: SocketAddr,
    cookie: &str,
    cache: &mut CacheSim,
    asset: &Value,
    max_buscas: Option<usize>,
) -> Vec<(u64, u64)> {
    let url = asset["url"].as_str().unwrap();
    let segs = asset["segmentos"].as_array().unwrap();
    let mut buscados = Vec::new();
    for s in segs {
        let indice = s["indice"].as_u64().unwrap();
        let chave = chave_seg(url, indice);
        let integro = cache.get(&chave).is_some_and(|b| {
            b.len() as u64 == s["bytes"].as_u64().unwrap()
                && sha256_hex(b) == s["sha256"].as_str().unwrap()
        });
        if integro {
            continue;
        }
        if max_buscas.is_some_and(|m| buscados.len() >= m) {
            break;
        }
        cache.remove(&chave);
        let inicio = s["inicio"].as_u64().unwrap();
        let fim = s["fim"].as_u64().unwrap();
        let bytes = buscar_faixa(addr, cookie, url, inicio, fim).await;
        assert_eq!(
            sha256_hex(&bytes),
            s["sha256"].as_str().unwrap(),
            "segmento {indice} recém-baixado confere"
        );
        buscados.push((inicio, fim));
        cache.insert(chave, bytes);
    }
    buscados
}

fn remontar(cache: &CacheSim, asset: &Value) -> Vec<u8> {
    let url = asset["url"].as_str().unwrap();
    let mut out = Vec::new();
    for s in asset["segmentos"].as_array().unwrap() {
        let seg = &cache[&chave_seg(url, s["indice"].as_u64().unwrap())];
        out.extend_from_slice(seg);
    }
    out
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

async fn montar_segmentado(rotulo: &str, clip: Vec<u8>) -> Fixture {
    let base =
        std::env::temp_dir().join(format!("quati_m4b_test_{}_{}", std::process::id(), rotulo));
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
    state.precache_config.taxa_kbps = 0;
    state.precache_config.jitter_max_ms = 0;
    // Segmentos pequenos para o teste: vídeo de 3.000 bytes vira 3 segmentos.
    state.precache_config.segmento_bytes = 1_000;
    state.precache_config.segmentar_acima_bytes = 1_024;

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

    async fn manifesto(&self) -> Value {
        let (st, _, body) = http_req(
            self.addr,
            "GET",
            &format!("/api/sessao/{}/precache/manifesto", self.sessao_id),
            Some(&self.est1_cookie),
            None,
            None,
        )
        .await;
        assert_eq!(st, 200);
        serde_json::from_slice(&body).unwrap()
    }
}

fn clip_exemplo() -> Vec<u8> {
    (0..3_000u32).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn test_m4b_manifesto_segmentado_e_retomada_entre_recarregamentos() {
    let clip = clip_exemplo();
    let fx = montar_segmentado("retomada", clip.clone()).await;
    let man = fx.manifesto().await;

    // Manifesto segmentado: vídeo de 3.000 bytes → 3 segmentos de 1.000,
    // cada um com faixa, tamanho e sha-256 próprio conferível à mão.
    assert_eq!(man["segmento_bytes"], 1_000);
    assert_eq!(man["segmentar_acima_bytes"], 1_024);
    let assets = man["assets"].as_array().unwrap();
    let video = assets
        .iter()
        .find(|a| a["path"] == "ativos/clip.mp4")
        .expect("clip.mp4 no manifesto");
    assert_eq!(video["sha256"], sha256_hex(&clip));
    let segs = video["segmentos"].as_array().expect("vídeo segmentado");
    assert_eq!(segs.len(), 3);
    for (i, s) in segs.iter().enumerate() {
        let inicio = (i * 1_000) as u64;
        assert_eq!(s["indice"], i);
        assert_eq!(s["inicio"], inicio);
        assert_eq!(s["fim"], inicio + 999);
        assert_eq!(s["bytes"], 1_000);
        assert_eq!(
            s["sha256"],
            sha256_hex(&clip[inicio as usize..(inicio + 1_000) as usize])
        );
    }
    // Asset pequeno continua item único, sem campo de segmentos.
    let foto = assets
        .iter()
        .find(|a| a["path"] == "ativos/foto.webp")
        .expect("foto.webp no manifesto");
    assert!(foto.get("segmentos").is_none());
    // Progresso conta segmentos: 3 do vídeo + 1 da foto.
    assert_eq!(man["total_unidades"], 4);

    // Página do estudante segue < 50 KB e traz o cliente segmentado.
    let (st, _, sala_html) = http_req(
        fx.addr,
        "GET",
        &format!("/sala/{}", fx.sessao_id),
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
    assert!(String::from_utf8_lossy(&sala_html).contains("#seg="));

    // Primeira passada interrompida: só 2 segmentos baixados ("página fechou").
    let mut cache: CacheSim = HashMap::new();
    let buscados = sincronizar_asset(fx.addr, &fx.est1_cookie, &mut cache, video, Some(2)).await;
    assert_eq!(buscados, vec![(0, 999), (1_000, 1_999)]);
    assert_eq!(cache.len(), 2);

    // "Recarregamento": nova passada, mesmo cache → busca SÓ o segmento que falta.
    let buscados = sincronizar_asset(fx.addr, &fx.est1_cookie, &mut cache, video, None).await;
    assert_eq!(buscados, vec![(2_000, 2_999)]);
    assert_eq!(cache.len(), 3);

    // Remontagem a partir dos segmentos confere com o hash completo.
    let remontado = remontar(&cache, video);
    assert_eq!(remontado, clip);
    assert_eq!(sha256_hex(&remontado), video["sha256"].as_str().unwrap());

    // Terceira passada (outro recarregamento): nada é buscado de novo.
    let buscados = sincronizar_asset(fx.addr, &fx.est1_cookie, &mut cache, video, None).await;
    assert!(buscados.is_empty());

    // Prontidão contando segmentos: est1 completo (4/4), est2 parcial (2/4).
    let (st, _, _) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{}/precache/progresso", fx.sessao_id),
        Some(&fx.est1_cookie),
        None,
        Some(&json!({ "prontos": 4, "total": 4 })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _, _) = http_req(
        fx.addr,
        "POST",
        &format!("/api/sessao/{}/precache/progresso", fx.sessao_id),
        Some(&fx.est2_cookie),
        None,
        Some(&json!({ "prontos": 2, "total": 4 })),
    )
    .await;
    assert_eq!(st, 200);
    let (st, _, body) = http_req(
        fx.addr,
        "GET",
        &format!("/api/sessao/{}/precache/prontidao", fx.sessao_id),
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
    assert_eq!(pron["total_assets"], 4);

    fx.encerrar().await;
}

#[tokio::test]
async fn test_m4b_segmento_adulterado_e_rebaixado_isoladamente() {
    let clip = clip_exemplo();
    let fx = montar_segmentado("adulterado", clip.clone()).await;
    let man = fx.manifesto().await;
    let video = man["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["path"] == "ativos/clip.mp4")
        .unwrap()
        .clone();
    let url = video["url"].as_str().unwrap().to_string();

    // Download completo dos 3 segmentos.
    let mut cache: CacheSim = HashMap::new();
    let buscados = sincronizar_asset(fx.addr, &fx.est1_cookie, &mut cache, &video, None).await;
    assert_eq!(buscados.len(), 3);
    let seg0_antes = cache[&chave_seg(&url, 0)].clone();
    let seg2_antes = cache[&chave_seg(&url, 2)].clone();

    // Adultera o segmento do meio no cache (como um cache corrompido faria).
    cache.get_mut(&chave_seg(&url, 1)).unwrap()[0] ^= 0xFF;

    // Nova passada: detecta pelo hash e re-baixa SÓ o segmento adulterado.
    let buscados = sincronizar_asset(fx.addr, &fx.est1_cookie, &mut cache, &video, None).await;
    assert_eq!(buscados, vec![(1_000, 1_999)]);
    // Os demais segmentos nem foram tocados.
    assert_eq!(cache[&chave_seg(&url, 0)], seg0_antes);
    assert_eq!(cache[&chave_seg(&url, 2)], seg2_antes);

    // E a remontagem volta a conferir com o hash completo do asset.
    let remontado = remontar(&cache, &video);
    assert_eq!(remontado, clip);
    assert_eq!(sha256_hex(&remontado), video["sha256"].as_str().unwrap());

    fx.encerrar().await;
}
