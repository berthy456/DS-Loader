use aes::Aes256;
use cipher::generic_array::GenericArray;
use cipher::{BlockDecrypt, BlockEncrypt, KeyInit};

fn cipher(key: &[u8]) -> Option<Aes256> {
    if key.len() != 32 {
        return None;
    }
    Some(Aes256::new_from_slice(key).ok()?)
}

pub fn ecb_encrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() % 16 != 0 {
        return None;
    }
    let c = cipher(key)?;
    let mut out = data.to_vec();
    for blk in out.chunks_exact_mut(16) {
        c.encrypt_block(GenericArray::from_mut_slice(blk));
    }
    Some(out)
}

pub fn ecb_decrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() % 16 != 0 {
        return None;
    }
    let c = cipher(key)?;
    let mut out = data.to_vec();
    for blk in out.chunks_exact_mut(16) {
        c.decrypt_block(GenericArray::from_mut_slice(blk));
    }
    Some(out)
}