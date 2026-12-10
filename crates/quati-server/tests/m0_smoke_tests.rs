use quati_db::connect_and_migrate;
use quati_server::app_router;
use quati_server::pbkdf2_auth::{
    calibrate_pbkdf2_iterations, hash_password_phc, verify_password_phc,
};
use tokio::net::TcpListener;

#[test]
fn test_pbkdf2_phc_roundtrip_and_calibration() {
    let phc = hash_password_phc("senha-segura-123", 20_000).expect("hash should succeed");
    assert!(phc.starts_with("$pbkdf2-sha256$"));
    assert!(verify_password_phc("senha-segura-123", &phc).unwrap());
    assert!(!verify_password_phc("senha-errada", &phc).unwrap());

    let (recommended, _measured_ms) = calibrate_pbkdf2_iterations(50);
    assert!(recommended >= 20_000);
}

#[tokio::test]
async fn test_axum_health_endpoint_with_sqlite_wal() {
    let db_path = std::env::temp_dir().join(format!("quati_srv_test_{}.db", std::process::id()));
    let _ = std::fs::remove_file(&db_path);
    let url = format!("sqlite://{}", db_path.display());

    let pool = connect_and_migrate(&url).await.unwrap();
    let app = app_router(pool.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Simple HTTP/1.1 GET /health over TcpStream (no extra test HTTP client needed)
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "unexpected response: {resp}"
    );
    assert!(resp.contains(r#""status":"ok""#), "body: {resp}");
    assert!(resp.contains(r#""db":"wal""#), "body: {resp}");

    server.abort();
    pool.close().await;
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
}
