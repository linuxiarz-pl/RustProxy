fn request_id_hash(sequence: u64) -> String {
    use sha2::{Digest, Sha256};

    // Thread-local CSPRNG is seeded (and periodically reseeded) from the OS.
    // Do not make a getrandom syscall on the hot path for every HTTP request.
    // Keep hashing the per-process sequence as before for the same ID format.
    let nonce: [u8; 32] = rand::random();
    let mut hash = Sha256::new();
    hash.update(sequence.to_be_bytes());
    hash.update(nonce);
    request_id_hex(&hash.finalize())
}

fn request_id_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    // Encode two ASCII bytes per digest byte in one allocation; avoid 64
    // separate String::push bounds checks for the 32-byte SHA-256 digest.
    let mut encoded = vec![0u8; digest.len() * 2];
    for (i, &byte) in digest.iter().enumerate() {
        encoded[2 * i] = HEX[(byte >> 4) as usize];
        encoded[2 * i + 1] = HEX[(byte & 0x0f) as usize];
    }
    String::from_utf8(encoded).expect("hex digits are always valid UTF-8")
}

#[cfg(test)]
include!("request_id/tests.rs");
