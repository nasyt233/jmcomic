//! JMComic API signing/decryption and image strip-scrambling helpers.

use crate::error::{Error, Result};
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecryptMut, KeyInit};
use aes::Aes256;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use md5::{Digest, Md5};
use serde_json::Value;

pub(crate) const APP_VERSION: &str = "2.1.15";
pub(crate) const APP_TOKEN_SECRET: &str = "185Hcomic3PAPP7R";
pub(crate) const APP_TOKEN_SECRET_2: &str = "18comicAPPContent";
pub(crate) const APP_DATA_SECRET: &str = "185Hcomic3PAPP7R";

/// Lower-case MD5 hex digest of a UTF-8 string.
pub(crate) fn md5_hex(input: &str) -> String {
    hex::encode(Md5::digest(input.as_bytes()))
}

/// Build the `(token, tokenparam)` headers for a request timestamp.
pub(crate) fn token_and_tokenparam(ts: i64, version: &str, secret: &str) -> (String, String) {
    (md5_hex(&format!("{ts}{secret}")), format!("{ts},{version}"))
}

/// Decrypt the mobile API's `data` field: Base64 + AES-256-ECB + PKCS#7.
///
/// `key = md5_hex("{ts}{APP_DATA_SECRET}")`, used as 32 ASCII bytes.
pub fn decrypt_api_bytes(data_b64: &str, ts: i64) -> Result<Vec<u8>> {
    let mut buf = STANDARD
        .decode(data_b64.trim())
        .map_err(|e| Error::Decode(format!("base64: {e}")))?;
    if buf.is_empty() || buf.len() % 16 != 0 {
        return Err(Error::Decode("invalid AES block length".into()));
    }

    let key_hex = md5_hex(&format!("{ts}{APP_DATA_SECRET}"));
    let key: [u8; 32] = key_hex
        .as_bytes()
        .try_into()
        .map_err(|_| Error::Decode("invalid AES key length".into()))?;

    let mut cipher = Aes256::new(GenericArray::from_slice(&key));
    for chunk in buf.as_chunks_mut::<16>().0 {
        let block = GenericArray::from_mut_slice(chunk);
        cipher.decrypt_block_mut(block);
    }

    let pad = *buf
        .last()
        .ok_or_else(|| Error::Decode("empty plaintext".into()))? as usize;
    if pad == 0 || pad > 16 || pad > buf.len() {
        return Err(Error::Decode("invalid PKCS#7 padding".into()));
    }
    if buf[buf.len() - pad..].iter().any(|b| *b as usize != pad) {
        return Err(Error::Decode("invalid PKCS#7 padding bytes".into()));
    }
    buf.truncate(buf.len() - pad);
    Ok(buf)
}

/// Decrypt and parse the mobile API's `data` field into JSON.
pub fn decrypt_api_json(data_b64: &str, ts: i64) -> Result<Value> {
    let plain = decrypt_api_bytes(data_b64, ts)?;
    serde_json::from_slice(&plain).map_err(Error::from)
}

/// Number of vertical strips used to scramble an image.
///
/// This mirrors `jmcomic.JmImageTool.get_num`: images older than `scramble_id`
/// are not scrambled, newer images use 10 strips up to the 421926 boundary and
/// an MD5-derived even strip count afterwards. `file_name` is the page name
/// **without** its extension (e.g. `00001`), matching the Python library.
/// `0` means "do not decode".
pub fn scramble_num(scramble_id: u64, aid: u64, file_name: &str) -> u32 {
    if aid < scramble_id {
        return 0;
    }
    const SCRAMBLE_268850: u64 = 268_850;
    const SCRAMBLE_421926: u64 = 421_926;

    if aid < SCRAMBLE_268850 {
        return 10;
    }

    let modulo = if aid < SCRAMBLE_421926 { 10u16 } else { 8u16 };
    let digest = Md5::digest(format!("{aid}{file_name}").as_bytes());
    let hex_digest = hex::encode(digest);
    // Python uses ord() of the final hex character (not its numeric value).
    let last_ascii = *hex_digest.as_bytes().last().unwrap_or(&b'0');
    let value = ((last_ascii as u16) % modulo) * 2 + 2;
    value as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{BlockEncryptMut, BlockSizeUser};

    fn pkcs7(data: &[u8]) -> Vec<u8> {
        let pad = 16 - (data.len() % 16);
        let mut out = data.to_vec();
        out.resize(out.len() + pad, pad as u8);
        out
    }

    fn encrypt(data: &str, ts: i64) -> String {
        let key_hex = md5_hex(&format!("{ts}{APP_DATA_SECRET}"));
        let key: [u8; 32] = key_hex.as_bytes().try_into().unwrap();
        let mut buf = pkcs7(data.as_bytes());
        let mut cipher = Aes256::new(GenericArray::from_slice(&key));
        for chunk in buf.chunks_exact_mut(Aes256::block_size()) {
            cipher.encrypt_block_mut(GenericArray::from_mut_slice(chunk));
        }
        STANDARD.encode(&buf)
    }

    #[test]
    fn decrypts_encrypted_json() {
        let ts = 1_700_566_805;
        let payload = r#"{"msg":"Jcoin:40 EXP:40","n":1}"#;
        let encrypted = encrypt(payload, ts);
        let value = decrypt_api_json(&encrypted, ts).unwrap();
        assert_eq!(value["msg"], "Jcoin:40 EXP:40");
        assert_eq!(value["n"], 1);
    }

    #[test]
    fn rejects_bad_base64_and_wrong_timestamp() {
        let ts = 1_700_566_805;
        assert!(decrypt_api_json("not base64!", ts).is_err());
        let encrypted = encrypt(r#"{"ok":true}"#, ts);
        assert!(decrypt_api_json(&encrypted, ts + 1).is_err());
    }

    #[test]
    fn token_matches_reference() {
        let (token, tokenparam) = token_and_tokenparam(1_700_566_805, "2.1.15", APP_TOKEN_SECRET);
        assert_eq!(token, "cce2cb071cd0cf371a2e34fd5ad66fd6");
        assert_eq!(tokenparam, "1700566805,2.1.15");
    }

    #[test]
    fn scramble_counts_match_python_reference() {
        assert_eq!(scramble_num(220_980, 100_000, "00001"), 0);
        assert_eq!(scramble_num(220_980, 300_000, "00001"), 16);
        assert_eq!(scramble_num(421_926, 500_000, "00001"), 12);
        assert_eq!(scramble_num(220_980, 1_487_787, "00001"), 6);
        assert_eq!(scramble_num(220_980, 1_487_787, "00002"), 8);
        assert_eq!(scramble_num(220_980, 1_480_318, "00001"), 2);
        assert_eq!(scramble_num(220_980, 1_325_035, "00001"), 10);
    }
}
