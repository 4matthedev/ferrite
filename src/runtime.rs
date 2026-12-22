//! Java runtime auto-management: pick the right Temurin JDK for a Minecraft
//! version (8 for ≤1.16, 17 for 1.17–1.20.4, 21 for 1.20.5+), download it from
//! the Adoptium API, verify its SHA256, and cache it in the profile's `runtime/`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::mojang::http_client;

const ADOPTIUM_LATEST: &str = "https://api.adoptium.net/v3/assets/latest";

/// Java major Minecraft needs, per the official launcher rules:
/// 8 for ≤1.16, 17 for 1.17–1.20.4, 21 for 1.20.5+.
///
/// Ids that don't parse as `1.x.y` (old snapshot formats like `24w03a`) fall
/// back to the newest runtime; an explicit java path overrides everything.
pub fn java_major_for_version(version: &str) -> u32 {
    let mut parts = version.split(['.', '-']);
    let major = parts.next().and_then(|s| s.parse::<u32>().ok());
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok());
    let patch = parts.next().and_then(|s| s.parse::<u32>().ok());

    if major != Some(1) {
        return 21;
    }
    match minor {
        Some(m) if m <= 16 => 8,
        Some(17..=19) => 17,
        Some(20) if patch.unwrap_or(0) <= 4 => 17,
        _ => 21,
    }
}

#[derive(Deserialize)]
struct AdoptiumRelease {
    binary: AdoptiumBinary,
}

#[derive(Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Deserialize)]
struct AdoptiumPackage {
    name: String,
    link: String,
    /// SHA256 of the package.
    checksum: String,
}

/// Map the host to Adoptium's os/arch names.
fn adoptium_target() -> Result<(&'static str, &'static str)> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "mac",
        "windows" => "windows",
        other => {
            return Err(Error::Other(format!(
                "no Adoptium Java build known for OS '{other}'"
            )))
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => {
            return Err(Error::Other(format!(
                "no Adoptium Java build known for arch '{other}'"
            )))
        }
    };
    Ok((os, arch))
}

/// Latest JDK package for `major` on this host.
async fn fetch_latest_package(major: u32) -> Result<AdoptiumPackage> {
    let (os, arch) = adoptium_target()?;
    let url =
        format!("{ADOPTIUM_LATEST}/{major}/hotspot?os={os}&architecture={arch}&image_type=jdk");
    let client = http_client()?;
    let resp = client.get(&url).send().await?;
    let status = resp.status();
    let releases: Vec<AdoptiumRelease> = resp.json().await?;
    if !status.is_success() {
        return Err(Error::Other(format!(
            "Adoptium query for Java {major} failed ({status})"
        )));
    }
    releases
        .into_iter()
        .next()
        .map(|r| r.binary.package)
        .ok_or_else(|| Error::Other(format!("no Adoptium Java {major} build for {os}/{arch}")))
}

/// Ensure a JDK `major` exists under `<profile_dir>/runtime/java<major>` and
/// return its java binary path. Downloads + SHA256-verifies on first use only.
pub async fn ensure_runtime(profile_dir: &Path, major: u32) -> Result<PathBuf> {
    let home = profile_dir.join("runtime").join(format!("java{major}"));
    let bin = java_bin_path(&home);
    if bin.is_file() {
        return Ok(bin);
    }

    let package = fetch_latest_package(major).await?;
    let staging = profile_dir
        .join("runtime")
        .join(format!("java{major}.part"));
    std::fs::create_dir_all(&staging)?;

    if let Err(e) = download_and_extract(&package, &staging).await {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    // Temurin archives contain exactly one top-level directory (e.g.
    // jdk-17.0.21+2); move it into place so the cache lands atomically.
    let mut tops = std::fs::read_dir(&staging)?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    tops.retain(|p| p.is_dir());
    let Some(home_src) = tops.into_iter().next() else {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(Error::Other(
            "Java archive extracted with no top-level directory".into(),
        ));
    };
    if let Err(e) = std::fs::rename(&home_src, &home) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&staging);

    let bin = java_bin_path(&home);
    if !bin.is_file() {
        return Err(Error::Other(format!(
            "no java binary under {} after extraction",
            home.display()
        )));
    }
    Ok(bin)
}

fn java_bin_path(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("bin").join("java.exe")
    } else {
        home.join("bin").join("java")
    }
}

/// Download the package, verify its SHA256, and extract it into `staging`.
async fn download_and_extract(package: &AdoptiumPackage, staging: &Path) -> Result<()> {
    let client = http_client()?;
    let resp = client.get(&package.link).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Other(format!(
            "download {} failed ({status})",
            package.name
        )));
    }
    let bytes = resp.bytes().await?;

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let actual = hex_encode(&digest);
    if !actual.eq_ignore_ascii_case(&package.checksum) {
        return Err(Error::Sha256Mismatch {
            name: package.name.clone(),
            expected: package.checksum.clone(),
            actual,
        });
    }

    let file = staging.join("package");
    std::fs::write(&file, &bytes)?;
    let result = if package.name.ends_with(".zip") {
        crate::mojang::extract_zip_filtered(&file, staging, &None)
    } else {
        extract_tar_gz(&file, staging)
    };
    let _ = std::fs::remove_file(&file);
    result
}

fn extract_tar_gz(file: &Path, dst: &Path) -> Result<()> {
    let f = std::fs::File::open(file)?;
    let decoder = flate2::read::GzDecoder::new(f);
    let mut archive = tar::Archive::new(decoder);
    std::fs::create_dir_all(dst)?;
    archive
        .unpack(dst)
        .map_err(|e| Error::Other(format!("tar extract: {e}")))?;
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_major_follows_mojang_rules() {
        // Java 8 for ≤1.16
        assert_eq!(java_major_for_version("1.12.2"), 8);
        assert_eq!(java_major_for_version("1.16.5"), 8);
        assert_eq!(java_major_for_version("1.8"), 8);
        // Java 17 for 1.17–1.20.4
        assert_eq!(java_major_for_version("1.17"), 17);
        assert_eq!(java_major_for_version("1.18.2"), 17);
        assert_eq!(java_major_for_version("1.19.4"), 17);
        assert_eq!(java_major_for_version("1.20.1"), 17);
        assert_eq!(java_major_for_version("1.20.4"), 17);
        assert_eq!(java_major_for_version("1.20.2-rc1"), 17);
        // Java 21 for 1.20.5+
        assert_eq!(java_major_for_version("1.20.5"), 21);
        assert_eq!(java_major_for_version("1.20.6"), 21);
        assert_eq!(java_major_for_version("1.21"), 21);
        assert_eq!(java_major_for_version("1.21.4"), 21);
        // unparseable ids (old snapshot formats) fall back to newest
        assert_eq!(java_major_for_version("24w03a"), 21);
        assert_eq!(java_major_for_version("nonsense"), 21);
    }

    #[test]
    fn hex_encode_matches_known_vector() {
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xab, 0xff]), "000fabff");
    }

    /// End-to-end smoke test: download a real JDK, verify SHA256, extract,
    /// and run it. Ignored by default (network + ~190 MB); run with:
    /// `cargo test -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn downloads_java_and_runs_it() {
        let dir = std::env::temp_dir().join(format!(
            "ferrite-runtime-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let bin = ensure_runtime(&dir, 17)
            .await
            .expect("runtime download failed");
        assert!(bin.is_file());

        let out = std::process::Command::new(&bin)
            .arg("-version")
            .output()
            .expect("failed to run downloaded java");
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(text.contains("17"), "unexpected java -version: {text}");

        // second call must hit the cache (no re-download)
        let bin2 = ensure_runtime(&dir, 17)
            .await
            .expect("cached runtime failed");
        assert_eq!(bin, bin2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
