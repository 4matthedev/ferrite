//! Authentication: Microsoft (device code flow, milestone v0.2.0) and offline mode.
//!
//! Offline mode exists solely for LAN play and servers with `online-mode=false`.
//! It derives the UUID exactly the way vanilla Minecraft does — no auth bypass,
//! no session stealing, no token generation.

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{Error, Result};

/// Minecraft account profile as returned by `api.minecraftservices.com/minecraft/profile`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MinecraftProfile {
    pub username: String,
    pub uuid: Uuid,
}

/// Launcher-agnostic auth selection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Auth {
    Microsoft {
        access_token: String,
        profile: MinecraftProfile,
        /// Refresh token used for silent refresh on launch. Never uploaded anywhere.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refresh_token: Option<String>,
        /// Unix seconds when `access_token` expires, if known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<u64>,
    },
    Offline {
        username: String,
        uuid: Uuid,
    },
}

impl Auth {
    /// Username passed to the game via `--username`.
    pub fn username(&self) -> &str {
        match self {
            Auth::Microsoft { profile, .. } => &profile.username,
            Auth::Offline { username, .. } => username,
        }
    }

    /// UUID passed to the game via `--uuid`.
    pub fn uuid(&self) -> Uuid {
        match self {
            Auth::Microsoft { profile, .. } => profile.uuid,
            Auth::Offline { uuid, .. } => *uuid,
        }
    }

    /// Bearer token for `--token` (Microsoft only; offline mode passes a dummy token
    /// like vanilla's offline launcher does).
    pub fn token(&self) -> Option<&str> {
        match self {
            Auth::Microsoft { access_token, .. } => Some(access_token),
            Auth::Offline { .. } => None,
        }
    }

    /// Cached Microsoft refresh token, if this selection has one.
    pub fn ms_refresh_token(&self) -> Option<&str> {
        match self {
            Auth::Microsoft { refresh_token, .. } => refresh_token.as_deref(),
            Auth::Offline { .. } => None,
        }
    }

    /// Unix seconds when the stored Microsoft access token expires, if known.
    pub fn ms_expires_at(&self) -> Option<u64> {
        match self {
            Auth::Microsoft { expires_at, .. } => *expires_at,
            Auth::Offline { .. } => None,
        }
    }

    /// Build an offline auth selection, deriving the UUID the vanilla way.
    pub fn offline(username: &str) -> Result<Self> {
        if !is_valid_username(username) {
            return Err(Error::InvalidUsername(username.to_string()));
        }
        Ok(Auth::Offline {
            username: username.to_string(),
            uuid: offline_uuid(username),
        })
    }
}

/// Vanilla-compatible username rule: `^[A-Za-z0-9_]{1,16}$`.
pub fn is_valid_username(name: &str) -> bool {
    (1..=16).contains(&name.chars().count())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Derive an offline-mode UUID exactly the way Minecraft does:
/// MD5 of `"OfflinePlayer:" + username`, formatted as a UUID with version 3
/// and the RFC 4122 variant bits set.
pub fn offline_uuid(username: &str) -> Uuid {
    let mut hasher = Md5::new();
    hasher.update(b"OfflinePlayer:");
    hasher.update(username.as_bytes());
    let digest = hasher.finalize();

    let mut bytes: [u8; 16] = digest
        .as_slice()
        .try_into()
        .map_err(|_| Error::Other("unexpected md5 digest size".into()))
        .unwrap_or([0u8; 16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x30; // version 3
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    Uuid::from_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_matches_known_vectors() {
        assert_eq!(
            offline_uuid("test").as_simple().to_string(),
            "530fa97a357f3c1994d30c5c65c18fe8",
        );
        assert_eq!(
            offline_uuid("Notch").as_simple().to_string(),
            "b50ad385829d3141a2167e7d7539ba7f",
        );
    }

    #[test]
    fn offline_uuid_sets_version_and_variant_bits() {
        let u = offline_uuid("Anyone");
        assert_eq!(u.get_version_num(), 3);
        assert!(u.get_variant() == uuid::Variant::RFC4122);
    }

    #[test]
    fn username_validation() {
        assert!(is_valid_username("Notch"));
        assert!(is_valid_username("a"));
        assert!(is_valid_username("Player_1"));
        assert!(!is_valid_username(""));
        assert!(!is_valid_username(&"a".repeat(17)));
        assert!(!is_valid_username("bad name"));
        assert!(!is_valid_username("bad-name"));
        assert!(!is_valid_username("ünicode"));
    }

    #[test]
    fn offline_auth_rejects_bad_username() {
        assert!(Auth::offline("ok").is_ok());
        assert!(matches!(
            Auth::offline("nope!"),
            Err(Error::InvalidUsername(_))
        ));
    }

    #[test]
    fn auth_roundtrips_through_json() {
        let auth = Auth::offline("Steve").unwrap();
        let json = serde_json::to_string(&auth).unwrap();
        let back: Auth = serde_json::from_str(&json).unwrap();
        assert_eq!(back, auth);
    }
}
