//! Download a ggml whisper model. The upstream script has no checksums; known files use the Hugging Face LFS oid.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const KNOWN: &[(&str, &str)] = &[
    (
        "tiny.en",
        "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
    ),
    (
        "tiny",
        "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    ),
    (
        "base.en",
        "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    ),
    (
        "base",
        "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    ),
    (
        "small.en",
        "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
    ),
    (
        "small",
        "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    ),
    (
        "medium.en",
        "cc37e93478338ec7700281a7ac30a10128929eb8f427dda2e865faa8f6da4356",
    ),
    (
        "medium",
        "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    ),
];

pub fn model_file_name(name: &str) -> anyhow::Result<String> {
    let name = name.trim();
    let name = if name.is_empty() { "base.en" } else { name };
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        anyhow::bail!("model name {name} is not a plain whisper model id");
    }
    Ok(format!("ggml-{name}.bin"))
}

pub fn known_sha(name: &str) -> Option<&'static str> {
    let name = name.trim();
    let name = if name.is_empty() { "base.en" } else { name };
    KNOWN.iter().find(|(n, _)| *n == name).map(|(_, sha)| *sha)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

pub fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

pub fn ensure_model(
    name: &str,
    dir: &Path,
    mut progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    let file_name = model_file_name(name)?;
    let bare = file_name
        .trim_start_matches("ggml-")
        .trim_end_matches(".bin");
    fs::create_dir_all(dir)?;
    let dest = dir.join(&file_name);
    let expected = known_sha(bare);
    if dest.is_file() {
        let len = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        if len > 1_000_000 {
            match expected {
                Some(sha) => {
                    if sha256_file(&dest).ok().as_deref() == Some(sha) {
                        progress(len, len);
                        return Ok(dest);
                    }
                }
                None => {
                    progress(len, len);
                    return Ok(dest);
                }
            }
        }
    }
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file_name}");
    let tmp = dir.join(format!("{file_name}.part"));
    let client = reqwest::blocking::Client::builder()
        .user_agent("freefall-voice")
        .build()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut response = client
        .get(&url)
        .send()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if !response.status().is_success() {
        anyhow::bail!("download {url} returned {}", response.status());
    }
    let total = response.content_length().unwrap_or(0);
    let mut file = File::create(&tmp)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut got = 0u64;
    loop {
        let n = response
            .read(&mut buf)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        got += n as u64;
        progress(got, total);
    }
    file.sync_all()?;
    drop(file);
    if got < 1_000_000 {
        let _ = fs::remove_file(&tmp);
        anyhow::bail!("download of {file_name} was only {got} bytes");
    }
    let digest = hex_encode(&hasher.finalize());
    if let Some(sha) = expected {
        if !digest.eq_ignore_ascii_case(sha) {
            let _ = fs::remove_file(&tmp);
            anyhow::bail!("sha256 mismatch for {file_name}");
        }
    }
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_name_and_known_hash() {
        assert_eq!(model_file_name("").unwrap(), "ggml-base.en.bin");
        assert!(known_sha("base.en").unwrap().len() == 64);
        assert!(model_file_name("../etc").is_err());
    }

    #[test]
    fn sha256_of_abc() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
