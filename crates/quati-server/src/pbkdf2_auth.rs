use pbkdf2::password_hash::rand_core::OsRng;
use pbkdf2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use pbkdf2::{Algorithm, Params, Pbkdf2};
use std::time::Instant;

/// Hashes a password with PBKDF2-HMAC-SHA256 using a 128-bit random salt and PHC string format.
pub fn hash_password_phc(password: &str, iterations: u32) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    let params = Params {
        rounds: iterations,
        output_length: 32,
    };
    Pbkdf2
        .hash_password_customized(
            password.as_bytes(),
            Some(Algorithm::Pbkdf2Sha256.ident()),
            None,
            params,
            &salt,
        )
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// Verifies a password against a stored PBKDF2-HMAC-SHA256 PHC string.
pub fn verify_password_phc(password: &str, phc: &str) -> Result<bool, String> {
    let parsed = PasswordHash::new(phc).map_err(|e| e.to_string())?;
    match Pbkdf2.verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(pbkdf2::password_hash::Error::Password) => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

/// Benchmarks PBKDF2-HMAC-SHA256 on the current hardware and returns
/// `(recommended_iterations, measured_ms)` targeting `target_ms` (clamped to 20_000..=600_000).
pub fn calibrate_pbkdf2_iterations(target_ms: u64) -> (u32, u128) {
    let probe_rounds = 20_000u32;
    let phc = hash_password_phc("quati-calibration-probe", probe_rounds)
        .expect("calibration hash should succeed");

    let start = Instant::now();
    let _ = verify_password_phc("quati-calibration-probe", &phc);
    let elapsed_ms = start.elapsed().as_millis().max(1);

    let scaled = (u128::from(probe_rounds) * u128::from(target_ms)) / elapsed_ms;
    let recommended = (scaled as u32).clamp(20_000, 600_000);

    let verify_start = Instant::now();
    let check_phc = hash_password_phc("quati-calibration-probe", recommended)
        .expect("recommended hash should succeed");
    let _ = verify_password_phc("quati-calibration-probe", &check_phc);
    let measured_ms = verify_start.elapsed().as_millis();

    (recommended, measured_ms)
}
