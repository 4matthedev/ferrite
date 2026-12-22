//! Mojang version management: manifest parsing, version JSON, SHA1-verified
//! downloads, LWJGL natives extraction, asset indexes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const LIBRARY_BASE_URL: &str = "https://libraries.minecraft.net/";

// ---------- manifest ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VersionManifest {
    pub latest: Latest,
    pub versions: Vec<ManifestVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ManifestVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    #[serde(rename = "releaseTime")]
    pub release_time: String,
}

// ---------- version JSON ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Download {
    pub path: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<Download>,
    #[serde(default)]
    pub classifiers: HashMap<String, Download>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractRules {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    /// Feature rules (demo user, custom resolution, quick play…). Ferrite
    /// supports none of them, so any rule carrying `features` never matches.
    #[serde(default)]
    pub features: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
    #[serde(default)]
    pub extract: Option<ExtractRules>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)] // field names mirror Mojang's JSON keys
pub struct AssetIndexRef {
    pub sha1: String,
    pub url: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub totalSize: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)] // field names mirror Mojang's JSON keys
pub struct JavaVersion {
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub majorVersion: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionDownloads {
    pub client: Download,
    #[serde(default)]
    pub server: Option<Download>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<ArgTemplate>,
    #[serde(default)]
    pub jvm: Vec<ArgTemplate>,
}

/// One entry of `arguments.game` / `arguments.jvm`: either a bare string or a
/// `{rules, value}` object whose value is a string or a list of strings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgTemplate {
    Plain(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        value: ArgValue,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgValue {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)] // field names mirror Mojang's JSON keys
pub struct VersionJson {
    pub id: String,
    /// "release" | "snapshot" | "old_beta" | "old_alpha"
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub assets: Option<String>,
    #[serde(default)]
    pub assetIndex: Option<AssetIndexRef>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default, rename = "mainClass")]
    pub main_class: Option<String>,
    /// Legacy versions (<= 1.12) carry a single argument string instead of `arguments`.
    #[serde(default)]
    pub minecraftArguments: Option<String>,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    #[serde(default)]
    pub javaVersion: Option<JavaVersion>,
    #[serde(default)]
    pub downloads: Option<VersionDownloads>,
}

// ---------- rules ----------

/// Mojang platform rule evaluation. No rules => allowed everywhere.
pub fn rules_allow(rules: &[Rule]) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if !rule_matches(rule) {
            continue;
        }
        allowed = rule.action == "allow";
    }
    allowed
}

fn os_matches(os: Option<&OsRule>) -> bool {
    match os {
        None => true,
        Some(o) => {
            let name_ok = o.name.as_deref().is_none_or(|n| n == current_os_name());
            let arch_ok = o.arch.as_deref().is_none_or(|a| a == current_arch_name());
            name_ok && arch_ok
        }
    }
}

/// Full rule evaluation: OS match AND no unsupported feature requirements.
fn rule_matches(rule: &Rule) -> bool {
    rule.features.is_none() && os_matches(rule.os.as_ref())
}

fn current_os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "osx",
        _ => "linux",
    }
}

fn current_arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" | "arm64" => "arm64",
        "x86" => "x86",
        other => other,
    }
}

/// Natives classifier for the current platform, e.g. `natives-linux`.
pub fn natives_classifier() -> &'static str {
    match std::env::consts::OS {
        "windows" => "natives-windows",
        "macos" => "natives-osx",
        _ => "natives-linux",
    }
}

// ---------- fetching ----------

pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("ferrite/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

pub async fn fetch_manifest(client: &reqwest::Client) -> Result<VersionManifest> {
    let manifest = client
        .get(MANIFEST_URL)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(manifest)
}

pub async fn fetch_version_json(client: &reqwest::Client, url: &str) -> Result<VersionJson> {
    let version = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(version)
}

// ---------- verified downloads ----------

/// Download `url` to `dest` and verify its SHA1. Skips the transfer when the
/// file is already present and correct. Empty `expected_sha1` skips verification.
pub async fn download_verified(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha1: &str,
) -> Result<()> {
    if dest.is_file() && (expected_sha1.is_empty() || sha1_hex(dest)? == expected_sha1) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if !expected_sha1.is_empty() {
        use sha1::Digest;
        let mut hasher = sha1::Sha1::new();
        hasher.update(&bytes);
        let actual = hex_lower(&hasher.finalize());
        if actual != expected_sha1 {
            return Err(Error::Sha1Mismatch {
                url: url.to_string(),
                expected: expected_sha1.to_string(),
                actual,
            });
        }
    }
    // atomic: write to a sibling temp file, then rename
    let tmp = dest.with_file_name(format!(
        "{}.part",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
    ));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

pub fn sha1_hex(path: &Path) -> Result<String> {
    use sha1::Digest;
    let mut hasher = sha1::Sha1::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Resolve the artifact for a library: Mojang's `downloads.artifact` when present,
/// otherwise the canonical maven path under `LIBRARY_BASE_URL` (no sha1 → unverified).
/// Names are `group:artifact:version` or `group:artifact:version:classifier`.
pub fn library_artifact(lib: &Library) -> Option<Download> {
    if let Some(dl) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
        return Some(dl.clone());
    }
    let mut parts = lib.name.split(':');
    let (group, artifact, version) = (parts.next()?, parts.next()?, parts.next()?);
    let classifier = parts.next();
    let file = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.jar"),
        None => format!("{artifact}-{version}.jar"),
    };
    let rel = format!(
        "{}/{}/{}/{}",
        group.replace('.', "/"),
        artifact,
        version,
        file
    );
    let url = format!("{LIBRARY_BASE_URL}{rel}");
    Some(Download {
        path: rel,
        sha1: String::new(),
        size: 0,
        url,
    })
}

// ---------- install ----------

/// Install a version into a profile's runtime dir: client jar, libraries,
/// natives (extracted), asset index. Returns the client jar path.
pub async fn install_version(
    client: &reqwest::Client,
    profile_dir: &Path,
    version: &VersionJson,
) -> Result<PathBuf> {
    let runtime = profile_dir.join("runtime");
    let versions_dir = runtime.join("versions");
    let client_jar = versions_dir
        .join(&version.id)
        .join(format!("{}.jar", version.id));

    let downloads = version
        .downloads
        .as_ref()
        .ok_or_else(|| Error::UnsupportedVersion(version.id.clone()))?;
    download_verified(
        client,
        &downloads.client.url,
        &client_jar,
        &downloads.client.sha1,
    )
    .await?;

    let natives_dir = runtime.join("natives").join(&version.id);
    for lib in &version.libraries {
        if !rules_allow(&lib.rules) {
            continue;
        }
        let Some(artifact) = library_artifact(lib) else {
            continue;
        };
        let dest = runtime.join("libraries").join(&artifact.path);
        download_verified(client, &artifact.url, &dest, &artifact.sha1).await?;

        if lib.extract.is_some() {
            let classifier = natives_classifier();
            if let Some(natives) = lib
                .downloads
                .as_ref()
                .and_then(|d| d.classifiers.get(classifier))
            {
                let zip_path = runtime
                    .join("natives-tmp")
                    .join(format!("{}.zip", lib.name));
                download_verified(client, &natives.url, &zip_path, &natives.sha1).await?;
                extract_zip_filtered(&zip_path, &natives_dir, &lib.extract)?;
                let _ = std::fs::remove_file(&zip_path);
            }
        }
    }

    if let Some(index) = version.assetIndex.as_ref() {
        let index_id = version
            .assets
            .as_deref()
            .or(index.id.as_deref())
            .ok_or_else(|| Error::UnsupportedVersion(format!("{}: no asset id", version.id)))?;
        let index_path = runtime
            .join("assets")
            .join("indexes")
            .join(format!("{index_id}.json"));
        download_verified(client, &index.url, &index_path, &index.sha1).await?;
    }

    Ok(client_jar)
}

/// Download every object referenced by the version's asset index into
/// `<profile>/minecraft/assets/objects/<xx>/<hash>`. Returns the object count.
pub async fn install_assets(
    client: &reqwest::Client,
    profile_dir: &Path,
    version: &VersionJson,
) -> Result<usize> {
    let Some(index) = version.assetIndex.as_ref() else {
        return Ok(0); // very old versions have no asset index
    };
    let index_id = version
        .assets
        .as_deref()
        .or(index.id.as_deref())
        .ok_or_else(|| Error::UnsupportedVersion(format!("{}: no asset id", version.id)))?;
    let index_path = profile_dir
        .join("runtime")
        .join("assets")
        .join("indexes")
        .join(format!("{index_id}.json"));
    let raw = std::fs::read_to_string(&index_path)?;
    let parsed: serde_json::Value = serde_json::from_str(&raw)?;
    let objects = parsed
        .get("objects")
        .and_then(|o| o.as_object())
        .ok_or_else(|| Error::Other("asset index has no objects map".into()))?;

    let assets_dir = profile_dir.join("minecraft").join("assets").join("objects");
    let mut count = 0;
    for meta in objects.values() {
        let hash = meta
            .get("hash")
            .and_then(|h| h.as_str())
            .ok_or_else(|| Error::Other("asset object without hash".into()))?;
        let (prefix, hash) = hash.split_at(2);
        let url = format!("https://resources.download.minecraft.net/{prefix}/{hash}");
        let dest = assets_dir.join(prefix).join(hash);
        download_verified(client, &url, &dest, hash).await?;
        count += 1;
    }
    Ok(count)
}

/// Extract a zip, honoring Mojang `extract.exclude` prefix rules and refusing
/// entries that would escape the destination (zip-slip).
pub fn extract_zip_filtered(
    zip_path: &Path,
    dest: &Path,
    extract: &Option<ExtractRules>,
) -> Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| Error::Other(format!("bad zip {}: {e}", zip_path.display())))?;
    std::fs::create_dir_all(dest)?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| Error::Other(format!("zip entry {i}: {e}")))?;
        let Some(rel) = entry.enclosed_name() else {
            continue; // absolute paths / traversal
        };
        if entry.is_dir() {
            std::fs::create_dir_all(dest.join(rel))?;
            continue;
        }
        if let Some(rules) = extract {
            let as_str = rel.to_string_lossy();
            if rules
                .exclude
                .iter()
                .any(|ex| as_str.starts_with(ex.as_str()))
            {
                continue;
            }
        }
        let out = dest.join(rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST_FIXTURE: &str = r#"{
      "latest": { "release": "1.21.4", "snapshot": "26w12a" },
      "versions": [
        {
          "id": "1.21.4",
          "type": "release",
          "url": "https://piston-meta.mojang.com/v1/packages/aa/1.21.4.json",
          "releaseTime": "2024-12-03T12:27:71Z"
        },
        {
          "id": "26w12a",
          "type": "snapshot",
          "url": "https://piston-meta.mojang.com/v1/packages/bb/26w12a.json",
          "releaseTime": "2026-03-18T15:21:07Z"
        }
      ]
    }"#;

    #[test]
    fn parses_version_manifest() {
        let m: VersionManifest = serde_json::from_str(MANIFEST_FIXTURE).unwrap();
        assert_eq!(m.latest.release, "1.21.4");
        assert_eq!(m.latest.snapshot, "26w12a");
        assert_eq!(m.versions.len(), 2);
        assert_eq!(m.versions[0].kind, "release");
        assert_eq!(m.versions[0].release_time, "2024-12-03T12:27:71Z");
        assert!(m.versions[1].url.starts_with("https://"));
    }

    fn rule(action: &str, os: Option<&str>) -> Rule {
        Rule {
            action: action.into(),
            os: os.map(|n| OsRule {
                name: Some(n.into()),
                arch: None,
            }),
            features: None,
        }
    }

    #[test]
    fn rules_follow_mojang_semantics() {
        // no rules -> always allowed
        assert!(rules_allow(&[]));
        // allow for current OS only
        let current = current_os_name();
        assert!(rules_allow(&[rule("allow", Some(current))]));
        assert!(!rules_allow(&[rule("allow", Some("plan9"))]));
        // allow-all then disallow for current OS
        assert!(!rules_allow(&[
            rule("allow", None),
            rule("disallow", Some(current)),
        ]));
        // disallow-only rule with no matching allow: default-deny
        assert!(!rules_allow(&[rule("disallow", Some("plan9"))]));
        // the real-world pattern: allow-all, then disallow for specific OSes
        assert!(rules_allow(&[
            rule("allow", None),
            rule("disallow", Some("plan9")),
        ]));
    }

    #[test]
    fn library_fallback_url_is_maven_path() {
        let lib: Library =
            serde_json::from_str(r#"{"name": "org.lwjgl:lwjgl:3.0.5", "rules": []}"#).unwrap();
        let dl = library_artifact(&lib).unwrap();
        assert_eq!(dl.path, "org/lwjgl/lwjgl/3.0.5/lwjgl-3.0.5.jar");
        assert_eq!(
            dl.url,
            "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.0.5/lwjgl-3.0.5.jar"
        );
    }

    #[test]
    fn version_json_parses_modern_arguments() {
        let v: VersionJson = serde_json::from_str(
            r#"{
              "id": "1.20.1",
              "assets": "11",
              "mainClass": "net.minecraft.client.main.Main",
              "arguments": {
                "game": [
                  "--username", "%s%",
                  {"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": "-XstartOnFirstThread"}
                ],
                "jvm": ["-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump"]
              },
              "downloads": {
                "client": {"path": "x/y/1.20.1.jar", "sha1": "abc", "size": 1, "url": "https://example.com/1.20.1.jar"}
              }
            }"#,
        )
        .unwrap();
        assert_eq!(v.id, "1.20.1");
        let args = v.arguments.unwrap();
        assert!(matches!(&args.game[0], ArgTemplate::Plain(s) if s == "--username"));
        assert!(matches!(&args.game[2], ArgTemplate::Conditional { .. }));
        assert!(v.downloads.is_some());
        assert!(v.assetIndex.is_none());
    }

    #[test]
    fn arg_value_takes_string_or_list() {
        let one: ArgValue = serde_json::from_str("\"-Xmx4G\"").unwrap();
        let many: ArgValue = serde_json::from_str(r#"["-Xss1m", "-XX:+DoSomething"]"#).unwrap();
        assert!(matches!(one, ArgValue::One(s) if s == "-Xmx4G"));
        assert!(matches!(many, ArgValue::Many(v) if v.len() == 2));
    }

    #[test]
    fn feature_rules_never_match() {
        let mut r = rule("allow", None);
        r.features = Some(serde_json::json!({ "is_demo_user": true }));
        assert!(!rules_allow(&[r]));
    }

    #[test]
    fn classifier_name_fallback() {
        let lib: Library =
            serde_json::from_str(r#"{"name": "org.lwjgl:lwjgl-glfw:3.3.1:natives-linux"}"#)
                .unwrap();
        let dl = library_artifact(&lib).unwrap();
        assert_eq!(
            dl.path,
            "org/lwjgl/lwjgl-glfw/3.3.1/lwjgl-glfw-3.3.1-natives-linux.jar"
        );
    }
}
