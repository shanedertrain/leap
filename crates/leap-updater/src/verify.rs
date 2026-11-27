//! Cryptographic verification for LEAP release assets (GPL-3.0-or-later).
//!
//! Verifies:
//! 1. RFC 4880 v4 EdDSA (Ed25519) detached ASCII-armored signatures (`SHA256SUMS.txt.asc`)
//!    against LEAP's embedded release signing public key.
//! 2. SHA-256 digests of downloaded archives against `SHA256SUMS.txt`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::UpdateError;

/// Fingerprint of the official LEAP release signing key.
pub const RELEASE_SIGNING_KEY_FINGERPRINT: &str = "2E42CC548906C94F307308D08B08FF00398163AE";

/// Raw 32-byte Ed25519 public key extracted from OpenPGP key
/// `2E42CC548906C94F307308D08B08FF00398163AE` (`8B08FF00398163AE`).
pub const RELEASE_SIGNING_ED25519_PUBKEY: [u8; 32] = [
    0x57, 0xfc, 0x87, 0x80, 0x95, 0x88, 0xef, 0xd8, 0xa9, 0xa2, 0x04, 0x90, 0x14, 0x01, 0x65,
    0x44, 0x93, 0xfa, 0xc9, 0xf7, 0xcd, 0x34, 0x71, 0x65, 0xd1, 0x14, 0x5f, 0x3e, 0x83, 0x93,
    0xff, 0x44,
];

/// Compute lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_lower(&digest)
}

/// Stream-hash a file on disk and verify its lowercase SHA-256 matches `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, UpdateError> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex_lower(&hasher.finalize());
    let expected = expected_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(UpdateError::ChecksumMismatch {
            file: path.display().to_string(),
            expected,
            actual,
        });
    }
    Ok(actual)
}

/// Parse a `SHA256SUMS.txt` file into a map of `filename -> lowercase_hex_sha256`.
pub fn parse_sha256sums(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash) = parts.next() else { continue };
        let Some(rest) = parts.next() else { continue };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let filename = rest
            .trim()
            .trim_start_matches('*')
            .trim_start_matches("./")
            .to_string();
        if !filename.is_empty() {
            map.insert(filename, hash.to_ascii_lowercase());
        }
    }
    map
}

/// Verify an ASCII-armored RFC 4880 v4 EdDSA (Ed25519) detached signature over `data`
/// against the official embedded LEAP release signing key.
pub fn verify_release_signature(data: &[u8], armored_sig: &str) -> Result<(), UpdateError> {
    verify_openpgp_ed25519_detached(data, armored_sig, &RELEASE_SIGNING_ED25519_PUBKEY)
}

/// Verify an ASCII-armored RFC 4880 v4 EdDSA (Ed25519) detached signature over `data`
/// against an arbitrary 32-byte Ed25519 public key.
pub fn verify_openpgp_ed25519_detached(
    data: &[u8],
    armored_sig: &str,
    pubkey_bytes: &[u8; 32],
) -> Result<(), UpdateError> {
    let packet_stream = decode_pgp_armor(armored_sig)?;
    let (tag, body) = parse_single_pgp_packet(&packet_stream)?;
    if tag != 2 {
        return Err(UpdateError::SignatureInvalid(format!(
            "expected OpenPGP signature packet (tag 2), got tag {tag}"
        )));
    }
    if body.len() < 10 {
        return Err(UpdateError::SignatureInvalid(
            "OpenPGP signature packet too short".into(),
        ));
    }

    let version = body[0];
    if version != 4 {
        return Err(UpdateError::SignatureInvalid(format!(
            "unsupported OpenPGP signature version {version} (expected v4)"
        )));
    }
    let sig_type = body[1];
    if sig_type != 0x00 && sig_type != 0x01 {
        return Err(UpdateError::SignatureInvalid(format!(
            "unsupported OpenPGP signature type 0x{sig_type:02x}"
        )));
    }
    let pubkey_algo = body[2];
    if pubkey_algo != 22 {
        return Err(UpdateError::SignatureInvalid(format!(
            "unsupported OpenPGP public-key algorithm {pubkey_algo} (expected 22 = EdDSA)"
        )));
    }
    let hash_algo = body[3];

    let hashed_len = u16::from_be_bytes([body[4], body[5]]) as usize;
    let hashed_start = 6;
    let hashed_end = hashed_start + hashed_len;
    if hashed_end + 2 > body.len() {
        return Err(UpdateError::SignatureInvalid(
            "truncated hashed subpackets in OpenPGP signature".into(),
        ));
    }
    let hashed_subpackets = &body[hashed_start..hashed_end];

    let unhashed_len = u16::from_be_bytes([body[hashed_end], body[hashed_end + 1]]) as usize;
    let unhashed_end = hashed_end + 2 + unhashed_len;
    if unhashed_end + 2 > body.len() {
        return Err(UpdateError::SignatureInvalid(
            "truncated unhashed subpackets in OpenPGP signature".into(),
        ));
    }

    let hash_left16 = [body[unhashed_end], body[unhashed_end + 1]];
    let mut cursor = unhashed_end + 2;

    let r = read_ed25519_mpi(body, &mut cursor)?;
    let s = read_ed25519_mpi(body, &mut cursor)?;

    // Build RFC 4880 v4 signature hash input:
    // document bytes (canonicalized if text sig 0x01) || v4 header+hashed subpackets || v4 trailer.
    let mut trailer = Vec::with_capacity(6 + hashed_len + 6);
    trailer.push(4);
    trailer.push(sig_type);
    trailer.push(pubkey_algo);
    trailer.push(hash_algo);
    trailer.extend_from_slice(&(hashed_len as u16).to_be_bytes());
    trailer.extend_from_slice(hashed_subpackets);
    trailer.push(0x04);
    trailer.push(0xff);
    trailer.extend_from_slice(&((6 + hashed_len) as u32).to_be_bytes());

    let doc_bytes: std::borrow::Cow<'_, [u8]> = if sig_type == 0x01 {
        std::borrow::Cow::Owned(canonicalize_text_crlf(data))
    } else {
        std::borrow::Cow::Borrowed(data)
    };

    let digest: Vec<u8> = match hash_algo {
        8 => {
            let mut h = Sha256::new();
            h.update(&*doc_bytes);
            h.update(&trailer);
            h.finalize().to_vec()
        }
        9 => {
            let mut h = Sha384::new();
            h.update(&*doc_bytes);
            h.update(&trailer);
            h.finalize().to_vec()
        }
        10 => {
            let mut h = Sha512::new();
            h.update(&*doc_bytes);
            h.update(&trailer);
            h.finalize().to_vec()
        }
        other => {
            return Err(UpdateError::SignatureInvalid(format!(
                "unsupported OpenPGP hash algorithm {other} (expected SHA-256/384/512)"
            )));
        }
    };

    if digest.len() < 2 || digest[0] != hash_left16[0] || digest[1] != hash_left16[1] {
        return Err(UpdateError::SignatureInvalid(
            "OpenPGP signature hash prefix mismatch (data or signature modified)".into(),
        ));
    }

    let mut sig64 = [0u8; 64];
    sig64[..32].copy_from_slice(&r);
    sig64[32..].copy_from_slice(&s);

    let vk = VerifyingKey::from_bytes(pubkey_bytes)
        .map_err(|e| UpdateError::SignatureInvalid(format!("invalid Ed25519 public key: {e}")))?;
    let sig = Signature::from_bytes(&sig64);
    vk.verify_strict(&digest, &sig).map_err(|_| {
        UpdateError::SignatureInvalid(
            "Ed25519 signature verification failed against LEAP release signing key".into(),
        )
    })
}

fn read_ed25519_mpi(buf: &[u8], cursor: &mut usize) -> Result<[u8; 32], UpdateError> {
    if *cursor + 2 > buf.len() {
        return Err(UpdateError::SignatureInvalid(
            "truncated MPI length in OpenPGP signature".into(),
        ));
    }
    let bits = u16::from_be_bytes([buf[*cursor], buf[*cursor + 1]]) as usize;
    *cursor += 2;
    let nbytes = bits.div_ceil(8);
    if nbytes > 32 || *cursor + nbytes > buf.len() {
        return Err(UpdateError::SignatureInvalid(format!(
            "invalid Ed25519 MPI length ({bits} bits)"
        )));
    }
    let mut out = [0u8; 32];
    out[32 - nbytes..].copy_from_slice(&buf[*cursor..*cursor + nbytes]);
    *cursor += nbytes;
    Ok(out)
}

fn canonicalize_text_crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'\r' && i + 1 < data.len() && data[i + 1] == b'\n' {
            out.extend_from_slice(b"\r\n");
            i += 2;
        } else if data[i] == b'\n' {
            out.extend_from_slice(b"\r\n");
            i += 1;
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn decode_pgp_armor(armored: &str) -> Result<Vec<u8>, UpdateError> {
    let mut in_block = false;
    let mut past_headers = false;
    let mut b64 = String::new();
    let mut crc_b64: Option<String> = None;

    for raw_line in armored.lines() {
        let line = raw_line.trim_end_matches('\r');
        if !in_block {
            if line.trim() == "-----BEGIN PGP SIGNATURE-----" {
                in_block = true;
            }
            continue;
        }
        if line.trim() == "-----END PGP SIGNATURE-----" {
            break;
        }
        if !past_headers {
            if line.trim().is_empty() {
                past_headers = true;
            }
            continue;
        }
        let trimmed = line.trim();
        if let Some(crc) = trimmed.strip_prefix('=') {
            crc_b64 = Some(crc.to_string());
        } else if !trimmed.is_empty() {
            b64.push_str(trimmed);
        }
    }

    if !in_block || b64.is_empty() {
        return Err(UpdateError::SignatureInvalid(
            "missing ASCII-armored PGP SIGNATURE block".into(),
        ));
    }

    let decoded = base64_decode(&b64)?;
    if let Some(crc_str) = crc_b64 {
        let crc_bytes = base64_decode(&crc_str)?;
        if crc_bytes.len() != 3 {
            return Err(UpdateError::SignatureInvalid(
                "invalid OpenPGP armor CRC-24 length".into(),
            ));
        }
        let expected_crc =
            ((crc_bytes[0] as u32) << 16) | ((crc_bytes[1] as u32) << 8) | (crc_bytes[2] as u32);
        let actual_crc = openpgp_crc24(&decoded);
        if actual_crc != expected_crc {
            return Err(UpdateError::SignatureInvalid(format!(
                "OpenPGP armor CRC-24 mismatch (expected 0x{expected_crc:06x}, got 0x{actual_crc:06x})"
            )));
        }
    }

    Ok(decoded)
}

fn parse_single_pgp_packet(data: &[u8]) -> Result<(u8, &[u8]), UpdateError> {
    if data.len() < 2 || (data[0] & 0x80) == 0 {
        return Err(UpdateError::SignatureInvalid(
            "invalid OpenPGP packet header".into(),
        ));
    }
    let b0 = data[0];
    let (tag, body_start, body_len) = if (b0 & 0x40) != 0 {
        // New packet format (RFC 4880 §4.2.2)
        let tag = b0 & 0x3f;
        let l0 = data[1] as usize;
        if l0 < 192 {
            (tag, 2, l0)
        } else if l0 < 224 {
            if data.len() < 3 {
                return Err(UpdateError::SignatureInvalid("truncated packet length".into()));
            }
            (tag, 3, ((l0 - 192) << 8) + (data[2] as usize) + 192)
        } else if l0 == 255 {
            if data.len() < 6 {
                return Err(UpdateError::SignatureInvalid("truncated packet length".into()));
            }
            let len = u32::from_be_bytes([data[2], data[3], data[4], data[5]]) as usize;
            (tag, 6, len)
        } else {
            return Err(UpdateError::SignatureInvalid(
                "partial-body-length signature packets are not supported".into(),
            ));
        }
    } else {
        // Old packet format (RFC 4880 §4.2.1)
        let tag = (b0 >> 2) & 0x0f;
        match b0 & 0x03 {
            0 => (tag, 2, data[1] as usize),
            1 => {
                if data.len() < 3 {
                    return Err(UpdateError::SignatureInvalid("truncated packet length".into()));
                }
                (tag, 3, u16::from_be_bytes([data[1], data[2]]) as usize)
            }
            2 => {
                if data.len() < 5 {
                    return Err(UpdateError::SignatureInvalid("truncated packet length".into()));
                }
                (
                    tag,
                    5,
                    u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as usize,
                )
            }
            _ => (tag, 1, data.len() - 1),
        }
    };

    if body_start + body_len > data.len() {
        return Err(UpdateError::SignatureInvalid(
            "OpenPGP packet extends past end of signature".into(),
        ));
    }
    Ok((tag, &data[body_start..body_start + body_len]))
}

fn openpgp_crc24(data: &[u8]) -> u32 {
    let mut crc: u32 = 0x00b7_04ce;
    for &b in data {
        crc ^= (b as u32) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if (crc & 0x0100_0000) != 0 {
                crc ^= 0x0186_4cfb;
            }
        }
    }
    crc & 0x00ff_ffff
}

fn base64_decode(input: &str) -> Result<Vec<u8>, UpdateError> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                return Err(UpdateError::SignatureInvalid(format!(
                    "invalid base64 character 0x{b:02x}"
                )));
            }
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real `SHA256SUMS.txt` from LEAP `v1.2.0` release.
    const V120_SHA256SUMS: &str = "\
1fafb7329a9fe7d3323ba432fa33cda7cda3a67f16b6ddf80d8aeb11ea2c33aa  leap-1.2.0-linux-x86_64.tar.gz\n\
fb9529a6e051b1227858cf5664619c37a0e7fb2112de70d38dcb70e9531b22c9  leap-1.2.0-macos-arm64.tar.gz\n\
314013334c56a1c160fedf4ce7077e855d3a070fb19509643c85ec871d868ab6  leap-1.2.0-src.tar.gz\n\
74f384ce12187b9520f613f733c956af1b1ef72f0df04fc77036903bf62ad77e  leap-1.2.0-windows-x86_64.zip\n";

    /// Real `SHA256SUMS.txt.asc` produced by `gpg --detach-sign -u 8B08FF00398163AE` for `v1.2.0`.
    const V120_SHA256SUMS_ASC: &str = "\
-----BEGIN PGP SIGNATURE-----\n\
\n\
iHUEABYKAB0WIQQuQsxUiQbJTzBzCNCLCP8AOYFjrgUCawl/PAAKCRCLCP8AOYFj\n\
riyRAQCU5VdyQV8ubp445bMkZjdKG+KAg5t20G44pRFGWJ/JbwEA02/41PCFl6KX\n\
TZkLckEV0Z1sVKB2umTJRrHEVcKBGA8=\n\
=ZAl5\n\
-----END PGP SIGNATURE-----\n";

    #[test]
    fn real_v120_openpgp_ed25519_signature_verifies() {
        verify_release_signature(V120_SHA256SUMS.as_bytes(), V120_SHA256SUMS_ASC)
            .expect("real v1.2.0 GPG signature must verify cleanly");
    }

    #[test]
    fn tampered_sha256sums_is_rejected() {
        let tampered = V120_SHA256SUMS.replace("1fafb732", "00000000");
        let err = verify_release_signature(tampered.as_bytes(), V120_SHA256SUMS_ASC)
            .expect_err("tampered data must fail signature verification");
        assert!(matches!(err, UpdateError::SignatureInvalid(_)));
    }

    #[test]
    fn wrong_public_key_is_rejected() {
        let mut wrong_key = RELEASE_SIGNING_ED25519_PUBKEY;
        wrong_key[0] ^= 0xff;
        let err = verify_openpgp_ed25519_detached(
            V120_SHA256SUMS.as_bytes(),
            V120_SHA256SUMS_ASC,
            &wrong_key,
        )
        .expect_err("wrong public key must fail verification");
        assert!(matches!(err, UpdateError::SignatureInvalid(_)));
    }

    #[test]
    fn corrupted_crc24_armor_is_rejected() {
        let bad_crc = V120_SHA256SUMS_ASC.replace("=ZAl5", "=AAAA");
        let err = verify_release_signature(V120_SHA256SUMS.as_bytes(), &bad_crc)
            .expect_err("corrupted CRC24 must fail");
        assert!(matches!(err, UpdateError::SignatureInvalid(_)));
    }

    #[test]
    fn parse_sha256sums_extracts_all_four_assets() {
        let map = parse_sha256sums(V120_SHA256SUMS);
        assert_eq!(map.len(), 4);
        assert_eq!(
            map.get("leap-1.2.0-linux-x86_64.tar.gz").map(String::as_str),
            Some("1fafb7329a9fe7d3323ba432fa33cda7cda3a67f16b6ddf80d8aeb11ea2c33aa")
        );
        assert_eq!(
            map.get("leap-1.2.0-windows-x86_64.zip").map(String::as_str),
            Some("74f384ce12187b9520f613f733c956af1b1ef72f0df04fc77036903bf62ad77e")
        );
    }

    #[test]
    fn file_sha256_check_passes_and_catches_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sample.bin");
        std::fs::write(&p, b"leap-updater-payload").unwrap();
        let expected = sha256_hex(b"leap-updater-payload");
        assert_eq!(verify_file_sha256(&p, &expected).unwrap(), expected);
        let err = verify_file_sha256(&p, &"0".repeat(64)).unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
    }
}
