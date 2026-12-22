//! Microsoft account authentication: OAuth 2.0 device code flow, then the
//! Xbox Live → XSTS → Minecraft token chain. The Microsoft refresh token is
//! cached per profile so launches can silently renew an expired Minecraft token.
//!
//! No piracy, no token generation: the user signs in with their own Microsoft
//! account through Microsoft's official endpoints.

use serde::Deserialize;

use crate::auth::{Auth, MinecraftProfile};
use crate::error::{Error, Result};
use crate::mojang::http_client;

const MS_DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const MS_TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBL_AUTH_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_AUTH_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const SCOPE: &str = "XboxLive.signin offline_access";

/// What the UI shows while the user signs in at microsoft.com/link.
#[derive(Debug, Clone)]
pub struct DeviceCodeInfo {
    pub user_code: String,
    pub verification_uri: String,
    /// Seconds between token polls.
    pub interval: u64,
    /// Seconds until the device code expires.
    pub expires_in: u64,
}

/// Request a device code. Returns the code to display and the secret to poll with.
pub async fn start_device_login(client_id: &str) -> Result<(DeviceCodeInfo, String)> {
    let client = http_client()?;
    let resp = client
        .post(MS_DEVICE_CODE_URL)
        .form(&[("client_id", client_id), ("scope", SCOPE)])
        .send()
        .await?;
    let body = json_ok(resp, "device code request").await?;
    let info = DeviceCodeInfo {
        user_code: body["user_code"]
            .as_str()
            .ok_or_else(|| Error::Auth("device code response missing user_code".into()))?
            .to_string(),
        verification_uri: body["verification_uri"]
            .as_str()
            .ok_or_else(|| Error::Auth("device code response missing verification_uri".into()))?
            .to_string(),
        interval: body["interval"].as_u64().unwrap_or(5),
        expires_in: body["expires_in"].as_u64().unwrap_or(900),
    };
    let secret = body["device_code"]
        .as_str()
        .ok_or_else(|| Error::Auth("device code response missing device_code".into()))?
        .to_string();
    Ok((info, secret))
}

/// Poll Microsoft until the user finishes signing in, then run the full token
/// chain and return ready-to-launch auth.
pub async fn await_device_login(
    client_id: &str,
    secret: &str,
    info: &DeviceCodeInfo,
) -> Result<Auth> {
    let client = http_client()?;
    let deadline = tokio::time::Instant::now()
        + std::time::Duration::from_secs(info.expires_in.saturating_sub(30));
    let mut interval = std::time::Duration::from_secs(info.interval.max(1));

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Auth(
                "device code expired before sign-in completed".into(),
            ));
        }
        tokio::time::sleep(interval).await;

        let resp = client
            .post(MS_TOKEN_URL)
            .form(&[
                ("client_id", client_id),
                ("grant_type", "device_code"),
                ("device_code", secret),
                ("scope", SCOPE),
            ])
            .send()
            .await?;
        let status = resp.status();

        if status.is_success() {
            let tokens: MsTokens = resp.json().await?;
            return auth_from_ms_tokens(&client, tokens).await;
        }

        // 400s carry an OAuth error code in the JSON body.
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        match body["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += std::time::Duration::from_secs(5),
            Some("expired_token") => {
                return Err(Error::Auth(
                    "device code expired; start sign-in again".into(),
                ))
            }
            Some("authorization_declined") => {
                return Err(Error::Auth("sign-in was declined".into()))
            }
            other => {
                return Err(Error::Auth(format!(
                    "token poll failed ({status}): {other:?}"
                )))
            }
        }
    }
}

/// Exchange a cached Microsoft refresh token for fresh Minecraft auth.
pub async fn refresh(client_id: &str, refresh_token: &str) -> Result<Auth> {
    let client = http_client()?;
    let resp = client
        .post(MS_TOKEN_URL)
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", SCOPE),
        ])
        .send()
        .await?;
    let tokens: MsTokens = serde_json::from_value(json_ok(resp, "token refresh").await?)?;
    auth_from_ms_tokens(&client, tokens).await
}

/// True when a stored Microsoft token must be refreshed before launch.
pub fn needs_refresh(expires_at: Option<u64>) -> bool {
    match expires_at {
        None => true,
        // refresh a minute early to avoid edge-case expiry mid-launch
        Some(ts) => unix_now() + 60 >= ts,
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Parse a JSON response body; non-2xx becomes `Error::Auth` with status + body.
async fn json_ok(resp: reqwest::Response, what: &str) -> Result<serde_json::Value> {
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    if status.is_success() {
        Ok(body)
    } else {
        Err(Error::Auth(format!("{what} failed ({status}): {body}")))
    }
}

#[derive(Debug, Deserialize)]
struct MsTokens {
    access_token: String,
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

/// Microsoft access token → Xbox Live → XSTS → Minecraft → profile.
async fn auth_from_ms_tokens(client: &reqwest::Client, tokens: MsTokens) -> Result<Auth> {
    let expires_at = tokens.expires_in.map(|s| unix_now() + s);

    let (xbl_token, uhs) = xbl_authorize(client, &tokens.access_token).await?;
    let (xsts_token, _) = xsts_authorize(client, &xbl_token).await?;

    let resp = client
        .post(MC_LOGIN_URL)
        .json(&serde_json::json!({
            "identityToken": format!("XBL3.0 x={uhs};{xsts_token}"),
        }))
        .send()
        .await?;
    let mc = json_ok(resp, "Minecraft login").await?;
    let mc_token = mc["access_token"]
        .as_str()
        .ok_or_else(|| Error::Auth("Minecraft login response missing access_token".into()))?;
    let mc_expires_at = mc["expires_in"]
        .as_u64()
        .map(|s| unix_now() + s)
        .or(expires_at);

    let profile = fetch_minecraft_profile(client, mc_token).await?;
    Ok(Auth::Microsoft {
        access_token: mc_token.to_string(),
        profile,
        refresh_token: tokens.refresh_token,
        expires_at: mc_expires_at,
    })
}

async fn xbl_authorize(
    client: &reqwest::Client,
    ms_access_token: &str,
) -> Result<(String, String)> {
    let resp = client
        .post(XBL_AUTH_URL)
        .json(&serde_json::json!({
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
            "Properties": {
                "AuthMethod": "RPS",
                "SiteName": "user.auth.xboxlive.com",
                "RpsTicket": format!("d={ms_access_token}"),
            },
        }))
        .send()
        .await?;
    let body = json_ok(resp, "Xbox Live auth").await?;
    parse_xbl_response(&body)
}

async fn xsts_authorize(client: &reqwest::Client, xbl_token: &str) -> Result<(String, String)> {
    let resp = client
        .post(XSTS_AUTH_URL)
        .json(&serde_json::json!({
            "RelyingParty": "rp://api.minecraftservices.com/",
            "TokenType": "JWT",
            "Properties": {
                "SandboxId": "RETAIL",
                "UserTokens": [xbl_token],
            },
        }))
        .send()
        .await?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    if let Some(code) = body["XErr"].as_i64() {
        return Err(Error::Auth(xerr_message(code)));
    }
    if !status.is_success() {
        return Err(Error::Auth(format!("XSTS auth failed ({status}): {body}")));
    }
    parse_xbl_response(&body)
}

/// Shared shape of XBL/XSTS responses: a `Token` plus the user hash in `DisplayClaims`.
fn parse_xbl_response(body: &serde_json::Value) -> Result<(String, String)> {
    let token = body["Token"]
        .as_str()
        .ok_or_else(|| Error::Auth("XBL response missing Token".into()))?;
    let uhs = body["DisplayClaims"]["xui"][0]["uhs"]
        .as_str()
        .ok_or_else(|| Error::Auth("XBL response missing DisplayClaims uhs".into()))?;
    Ok((token.to_string(), uhs.to_string()))
}

async fn fetch_minecraft_profile(
    client: &reqwest::Client,
    mc_token: &str,
) -> Result<MinecraftProfile> {
    let resp = client
        .get(MC_PROFILE_URL)
        .bearer_auth(mc_token)
        .send()
        .await?;
    let body = json_ok(resp, "Minecraft profile fetch").await?;
    let username = body["name"]
        .as_str()
        .ok_or_else(|| Error::Auth("profile response missing name".into()))?;
    let uuid = body["id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::Auth("profile response missing id".into()))?;
    Ok(MinecraftProfile {
        username: username.to_string(),
        uuid,
    })
}

/// Human-readable messages for the XErr codes Xbox Live returns.
pub fn xerr_message(code: i64) -> String {
    match code {
        2148916233 => "No Xbox profile yet: sign in once at xbox.com to create one.".into(),
        2148916235 => "Xbox Live is not available in your country or region.".into(),
        2148916236 | 2148916237 => "Adult account verification required (South Korea).".into(),
        2148916238 => "Child account: an adult must add you to their Microsoft family.".into(),
        other => format!(
            "Xbox Live error {other}: see https://minecraft.wiki/w/Microsoft_authentication"
        ),
    }
}

/// Load the Microsoft OAuth client id from `FERRITE_MS_CLIENT_ID` or
/// `config.toml` in the Ferrite app-data dir. Never hardcoded.
pub fn load_client_id() -> Result<String> {
    if let Ok(id) = std::env::var("FERRITE_MS_CLIENT_ID") {
        if !id.trim().is_empty() {
            return Ok(id.trim().to_string());
        }
    }
    let path = dirs::data_local_dir()
        .ok_or(Error::MissingClientId)?
        .join("ferrite")
        .join("config.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| Error::MissingClientId)?;
    parse_client_id_from_config(&text).ok_or(Error::MissingClientId)
}

/// Minimal `client_id = "..."` extraction; the config file holds one key today.
fn parse_client_id_from_config(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("client_id") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let value = rest.trim().trim_matches(['"', '\'']);
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xerr_messages_cover_known_codes() {
        assert!(xerr_message(2148916233).contains("xbox.com"));
        assert!(xerr_message(2148916238).contains("family"));
        assert!(xerr_message(9999999999).contains("9999999999"));
    }

    #[test]
    fn config_parser_finds_client_id() {
        assert_eq!(
            parse_client_id_from_config("# comment\nclient_id = \"abc-123\"\n"),
            Some("abc-123".to_string())
        );
        assert_eq!(
            parse_client_id_from_config("client_id='xyz'"),
            Some("xyz".to_string())
        );
        assert_eq!(parse_client_id_from_config("other = 1"), None);
        assert_eq!(parse_client_id_from_config("client_id = \"\""), None);
    }

    #[test]
    fn needs_refresh_flags_missing_or_soon_expiry() {
        let now = unix_now();
        assert!(needs_refresh(None));
        assert!(needs_refresh(Some(now))); // expires now → refresh
        assert!(needs_refresh(Some(now + 30))); // within 60s margin → refresh
        assert!(!needs_refresh(Some(now + 3600)));
    }

    #[test]
    fn ms_tokens_parse_snake_case() {
        let json =
            r#"{"access_token":"a","refresh_token":"r","expires_in":3600,"token_type":"Bearer"}"#;
        let tokens: MsTokens = serde_json::from_str(json).unwrap();
        assert_eq!(tokens.access_token, "a");
        assert_eq!(tokens.refresh_token.as_deref(), Some("r"));
        assert_eq!(tokens.expires_in, Some(3600));
    }

    #[test]
    fn xbl_response_parses_token_and_uhs() {
        let json = r#"{"Token":"t","DisplayClaims":{"xui":[{"uhs":"u"}]}}"#;
        let body: serde_json::Value = serde_json::from_str(json).unwrap();
        let (token, uhs) = parse_xbl_response(&body).unwrap();
        assert_eq!(token, "t");
        assert_eq!(uhs, "u");
    }

    #[test]
    fn xbl_response_without_uhs_is_an_error() {
        let body: serde_json::Value = serde_json::from_str(r#"{"Token":"t"}"#).unwrap();
        assert!(matches!(parse_xbl_response(&body), Err(Error::Auth(_))));
    }
}
