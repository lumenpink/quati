//! Binário único do servidor Quati.

use quati_db::connect_and_migrate;
use quati_server::app_router;
use quati_server::pbkdf2_auth::calibrate_pbkdf2_iterations;
use tokio::net::TcpListener;

fn default_db_url() -> String {
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return format!("sqlite://{home}/quati/quati.db");
        }
    }
    "sqlite://quati/quati.db".to_string()
}

#[tokio::main]
async fn main() {
    if std::env::args().any(|a| a == "--benchmark-pbkdf2") {
        let (iterations, measured_ms) = calibrate_pbkdf2_iterations(75);
        println!(
            "PBKDF2-HMAC-SHA256 calibration: recommended_iterations={iterations} measured_verify_ms={measured_ms}"
        );
        return;
    }

    let db_url = std::env::var("QUATI_DB_URL").unwrap_or_else(|_| default_db_url());
    let bind_addr = std::env::var("QUATI_BIND").unwrap_or_else(|_| "0.0.0.0:3000".to_string());

    let pool = connect_and_migrate(&db_url)
        .await
        .expect("failed to initialize SQLite WAL database");
    let app = app_router(pool);

    let listener = TcpListener::bind(&bind_addr)
        .await
        .expect("failed to bind TCP listener");
    println!("quati-server listening on http://{bind_addr}");
    // #22: anuncia uma URL por interface de rede, com a porta efetiva,
    // para a turma saber onde entrar (0.0.0.0 nao e endereco utilizavel).
    let porta = listener.local_addr().map(|a| a.port()).unwrap_or_else(|_| {
        bind_addr
            .rsplit(':')
            .next()
            .and_then(|p| p.parse().ok())
            .unwrap_or(3000)
    });
    for linha in
        quati_server::rede::linhas_de_anuncio(&quati_server::rede::ips_das_interfaces(), porta)
    {
        println!("{linha}");
    }
    axum::serve(listener, app).await.expect("axum server error");
}
