// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stem model's weights: a file of 84 MB that isn't part of the app. It is
//! downloaded once, when asked for, from the Demucs author's own copy, and checked.
//! This is the only thing the app ever uses the network for.
//!
//! Not RT-safe.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// One exact version: the revision is part of the address.
const URL: &str = "https://huggingface.co/adefossez/HTDemucs/resolve/\
                   cbc8a9b1a87023b7fd74e7b3412e6321c0eab003/955717e8.safetensors";
const SHA256: &str = "d9fa14133cfcc034a6758923bb3a8ca9f8dfd0b582134643bbf83f72c17576dd";
const SIZE: u64 = 84_025_440;
/// Its size, in words.
pub const SIZE_TEXT: &str = "84 MB";

/// What there is of the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StemModel {
    Missing,
    /// On its way; the percentage done.
    Downloading(u8),
    Installed,
}

impl StemModel {
    pub fn current() -> Self {
        match path().is_file() {
            true => Self::Installed,
            false => Self::Missing,
        }
    }
}

/// Where the model is kept. A copy put there by hand (for a machine with no network)
/// does as well.
pub fn path() -> PathBuf {
    dj_platform::data_dir().join("models/htdemucs.safetensors")
}

/// Download the model to `target`. `progress` gets the percentage done, and stops the
/// download by returning false. `target` only appears once the file is whole and right.
pub fn download(target: &Path, progress: &mut dyn FnMut(u8) -> bool) -> Result<(), String> {
    // Only fails if one is installed already, which will do.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .user_agent("onset-dj")
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into();
    let response = agent.get(URL).call().map_err(|e| e.to_string())?;
    let body = response.into_body().into_reader();
    save(body, target, SIZE, SHA256, progress)
}

/// Write `body` to `target` if it has the size and checksum it should.
fn save(
    mut body: impl Read,
    target: &Path,
    size: u64,
    checksum: &str,
    progress: &mut dyn FnMut(u8) -> bool,
) -> Result<(), String> {
    let part = target.with_extension("part");
    let result = (|| {
        if let Some(folder) = target.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        let mut file = File::create(&part).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 1 << 16];
        let (mut done, mut said) = (0u64, None);
        loop {
            let n = body.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            if done > size {
                return Err("it isn't the file expected".to_string());
            }
            let percent = (done * 100 / size) as u8;
            if said != Some(percent) {
                said = Some(percent);
                if !progress(percent) {
                    return Err("stopped".to_string());
                }
            }
        }
        if done < size {
            return Err("the connection was cut".to_string());
        }
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != checksum {
            return Err("it isn't the file expected".to_string());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&part, target).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn keeps_only_the_right_file() {
        let folder = std::env::temp_dir().join(format!("onset-model-{}", std::process::id()));
        let target = folder.join("models/m.safetensors");
        let mut seen = Vec::new();
        let mut progress = |p| {
            seen.push(p);
            true
        };
        let mut attempt = |body: &[u8], size| save(body, &target, size, HELLO, &mut progress);
        assert!(attempt(b"hellO", 5).is_err());
        assert!(attempt(b"hell", 5).unwrap_err().contains("cut"));
        assert!(attempt(b"hello!", 5).is_err());
        assert!(!target.exists());
        attempt(b"hello", 5).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert_eq!(seen.last(), Some(&100));
        assert!(save(&b"hello"[..], &target, 5, HELLO, &mut |_| false).is_err());
        // Nothing half-done is left behind.
        let files = std::fs::read_dir(target.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Downloads the real thing: `cargo test -p dj-app -- --ignored real_download`.
    #[test]
    #[ignore = "uses the network"]
    fn real_download() {
        let folder = std::env::temp_dir().join(format!("onset-download-{}", std::process::id()));
        let target = folder.join("m.safetensors");
        download(&target, &mut |_| true).unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().len(), SIZE);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
