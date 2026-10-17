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
    let mut encoded = String::with_capacity(digest.len() * 2);
    for &byte in digest {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

#[cfg(test)]
include!("request_id/tests.rs");
