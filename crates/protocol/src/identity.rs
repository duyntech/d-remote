use rand::Rng;

const PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Generate a 9-digit numeric Device ID (e.g., "482910374").
pub fn generate_device_id() -> String {
    let mut rng = rand::thread_rng();
    let num: u32 = rng.gen_range(100_000_000..1_000_000_000);
    num.to_string()
}

/// Format a 9-digit Device ID as "123 456 789" for display.
pub fn format_device_id(id: &str) -> String {
    let clean = normalize_device_id(id);
    if clean.len() == 9 {
        format!("{} {} {}", &clean[0..3], &clean[3..6], &clean[6..9])
    } else {
        clean
    }
}

/// Strip spaces and hyphens from user-entered Device IDs.
pub fn normalize_device_id(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect()
}

/// Generate a 6-character unambiguous session password.
pub fn generate_session_password() -> String {
    let mut rng = rand::thread_rng();
    (0..6)
        .map(|_| {
            let idx = rng.gen_range(0..PASSWORD_ALPHABET.len());
            PASSWORD_ALPHABET[idx] as char
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_device_id_format_and_normalize() {
        let id = generate_device_id();
        assert_eq!(id.len(), 9);
        assert!(id.chars().all(|c| c.is_ascii_digit()));

        let formatted = format_device_id(&id);
        assert_eq!(formatted.len(), 11);
        assert_eq!(normalize_device_id(&formatted), id);
    }

    #[test]
    fn test_session_password() {
        let pw = generate_session_password();
        assert_eq!(pw.len(), 6);
        assert!(pw.bytes().all(|b| PASSWORD_ALPHABET.contains(&b)));
    }
}
