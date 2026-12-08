use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Generate a random 32-byte challenge nonce.
pub fn generate_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce);
    nonce
}

/// Compute HMAC-SHA256(password, nonce) as hex string.
pub fn compute_auth_hmac(password: &str, nonce: &[u8; 32]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(password.as_bytes()).expect("HMAC accepts keys of any size");
    mac.update(nonce);
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time verification of the client's HMAC response.
pub fn verify_auth_hmac(password: &str, nonce: &[u8; 32], response_hex: &str) -> bool {
    let Ok(provided) = hex::decode(response_hex) else {
        return false;
    };
    let mut mac =
        HmacSha256::new_from_slice(password.as_bytes()).expect("HMAC accepts keys of any size");
    mac.update(nonce);
    mac.verify_slice(&provided).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hmac_challenge_response() {
        let nonce = generate_nonce();
        let response = compute_auth_hmac("AB34CD", &nonce);
        assert!(verify_auth_hmac("AB34CD", &nonce, &response));
        assert!(!verify_auth_hmac("WRONG1", &nonce, &response));
        assert!(!verify_auth_hmac("AB34CD", &nonce, "not-hex"));
    }
}
