fn request_id_hash(sequence: u64) -> String {
    let mut token: [u8; 32] = rand::random();
    for (byte, sequence_byte) in token[..8].iter_mut().zip(sequence.to_be_bytes()) {
        *byte ^= sequence_byte;
    }
    request_id_hex(&token)
}

fn request_id_hex(digest: &[u8]) -> String {
    crate::hex::encode_lower(digest)
}

#[cfg(test)]
include!("tests.rs");
