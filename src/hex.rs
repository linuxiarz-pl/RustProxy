//! Lowercase hexadecimal encoding shared by SHA-256 checksums and request IDs.
//!
//! Keep this independent of SHA-2's output type: digest 0.11 uses HybridArray,
//! which no longer implements `LowerHex` for `format!("{:x}", digest)`.

pub(crate) fn encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = vec![0u8; bytes.len() * 2];
    for (i, &byte) in bytes.iter().enumerate() {
        encoded[2 * i] = HEX[(byte >> 4) as usize];
        encoded[2 * i + 1] = HEX[(byte & 0x0f) as usize];
    }
    String::from_utf8(encoded).expect("hex digits are always valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::encode_lower;
    use sha2::{Digest, Sha256};

    #[test]
    fn lowercase_hex_preserves_byte_order_and_width() {
        assert_eq!(encode_lower(&[]), "");
        assert_eq!(
            encode_lower(&[0, 1, 15, 16, 127, 128, 254, 255]),
            "00010f107f80feff"
        );
        assert_eq!(
            encode_lower(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
