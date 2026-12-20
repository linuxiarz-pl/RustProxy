pub(crate) fn encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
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
