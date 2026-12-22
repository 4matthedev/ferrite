//! Launch pipeline: build the JVM command line from Mojang's version JSON,
//! spawn the game as a subprocess, capture stdout/stderr.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::auth::Auth;
use crate::error::{Error, Result};
use crate::mojang::{rules_allow, ArgTemplate, ArgValue, VersionJson};

/// A fully resolved launch command.
#[derive(Debug, Clone)]
pub struct LaunchArgs {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
}

/// Expand Mojang `${placeholder}` templates against known values.
/// Unknown placeholders expand to "" (feature-gated args never reach here).
fn expand(template: &str, values: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find('}') {
            Some(end) => {
                let key = &rest[start + 2..start + 2 + end];
                if let Some(v) = values.get(key) {
                    out.push_str(v);
                }
                rest = &rest[start + 2 + end + 1..];
            }
            None => {
                // unterminated placeholder: keep the remainder verbatim
                out.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn expand_value(value: &ArgValue, values: &HashMap<&str, String>) -> Vec<String> {
    match value {
        ArgValue::One(s) => vec![expand(s, values)],
        ArgValue::Many(list) => list.iter().map(|s| expand(s, values)).collect(),
    }
}

fn expand_templates(templates: &[ArgTemplate], values: &HashMap<&str, String>) -> Vec<String> {
    let mut out = Vec::new();
    for t in templates {
        match t {
            ArgTemplate::Plain(s) => out.push(expand(s, values)),
            ArgTemplate::Conditional { rules, value } => {
                if rules_allow(rules) {
                    out.extend(expand_value(value, values));
                }
            }
        }
    }
    out
}

/// Build the complete launch command for an installed version.
///
/// `library_jars` are the classpath jars (client jar included by the caller?
/// no — caller passes library jars only; the client jar is appended here).
#[allow(clippy::too_many_arguments)]
pub fn build_launch_args(
    version: &VersionJson,
    profile_dir: &Path,
    client_jar: &Path,
    library_jars: &[PathBuf],
    auth: &Auth,
    java_path: &Path,
    memory_mb: u32,
    extra_jvm_args: &[String],
) -> Result<LaunchArgs> {
    let game_dir = profile_dir.join("minecraft");
    let natives_dir = profile_dir
        .join("runtime")
        .join("natives")
        .join(&version.id);
    let assets_root = game_dir.join("assets");
    let assets_index = version
        .assets
        .as_deref()
        .or(version.assetIndex.as_ref().and_then(|i| i.id.as_deref()))
        .unwrap_or("");

    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut cp_parts: Vec<String> = Vec::with_capacity(library_jars.len() + 1);
    cp_parts.push(client_jar.display().to_string());
    for jar in library_jars {
        cp_parts.push(jar.display().to_string());
    }
    let classpath = cp_parts.join(&sep.to_string());

    let mut values: HashMap<&str, String> = HashMap::new();
    values.insert("auth_player_name", auth.username().to_string());
    values.insert("auth_uuid", auth.uuid().as_simple().to_string());
    values.insert("auth_access_token", auth.token().unwrap_or("0").to_string());
    values.insert(
        "user_type",
        if matches!(auth, Auth::Microsoft { .. }) {
            "msa"
        } else {
            "legacy"
        }
        .to_string(),
    );
    values.insert(
        "version_type",
        version.kind.clone().unwrap_or_else(|| "release".into()),
    );
    values.insert("version_name", version.id.clone());
    values.insert("game_directory", game_dir.display().to_string());
    values.insert("assets_root", assets_root.display().to_string());
    values.insert("assets_index_name", assets_index.to_string());
    values.insert("natives_directory", natives_dir.display().to_string());
    values.insert("launcher_name", "Ferrite".to_string());
    values.insert("launcher_version", env!("CARGO_PKG_VERSION").to_string());
    values.insert("classpath", classpath.clone());
    values.insert("resolution_width", "854".to_string());
    values.insert("resolution_height", "480".to_string());

    // JVM arguments: version template first, then memory, then user extras.
    let mut jvm = Vec::new();
    if let Some(args) = &version.arguments {
        jvm.extend(expand_templates(&args.jvm, &values));
    }
    jvm.push(format!("-Xmx{memory_mb}M"));
    for extra in extra_jvm_args {
        jvm.push(extra.clone());
    }

    // Game arguments: modern `arguments.game` or legacy `minecraftArguments`.
    let game = match (&version.arguments, &version.minecraftArguments) {
        (Some(args), _) => expand_templates(&args.game, &values),
        (None, Some(legacy)) => legacy
            .split_whitespace()
            .map(|t| expand(t, &values))
            .collect(),
        (None, None) => {
            return Err(Error::UnsupportedVersion(format!(
                "{}: no arguments defined",
                version.id
            )))
        }
    };

    let main_class = version
        .main_class
        .as_deref()
        .ok_or_else(|| Error::UnsupportedVersion(version.id.clone()))?;

    let mut args = jvm;
    // Mojang's jvm template already carries `-cp ${classpath}`; only append
    // our own when the version JSON didn't provide one.
    if !args.iter().any(|a| a == "-cp") {
        args.push("-cp".to_string());
        args.push(classpath);
    }
    args.push(main_class.to_string());
    args.extend(game);

    Ok(LaunchArgs {
        program: java_path.to_path_buf(),
        args,
        working_dir: game_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version_json(id: &str, json: &str) -> VersionJson {
        serde_json::from_str(json).unwrap_or_else(|e| panic!("bad fixture for {id}: {e}"))
    }

    fn offline_auth() -> Auth {
        Auth::offline("Steve").unwrap()
    }

    #[test]
    fn expands_known_placeholders() {
        let mut values = HashMap::new();
        values.insert("auth_player_name", "Steve".to_string());
        values.insert("game_directory", "/games/steve".to_string());
        assert_eq!(
            expand(
                "--username ${auth_player_name} --gameDir ${game_directory}",
                &values
            ),
            "--username Steve --gameDir /games/steve"
        );
        // unknown placeholder -> empty, no leftover braces
        assert_eq!(expand("x${nope}y", &values), "xy");
        // unterminated placeholder is kept verbatim
        assert_eq!(expand("a${b", &values), "a${b");
        // multiple occurrences
        values.insert("v", "1.20".to_string());
        assert_eq!(expand("${v}-${v}", &values), "1.20-1.20");
    }

    #[test]
    fn builds_modern_launch_args() {
        let v = version_json(
            "modern",
            r#"{
              "id": "1.20.1",
              "type": "release",
              "assets": "5",
              "mainClass": "net.minecraft.client.main.Main",
              "arguments": {
                "game": [
                  "--username", "${auth_player_name}",
                  "--uuid", "${auth_uuid}",
                  "--accessToken", "${auth_access_token}",
                  {"rules": [{"action": "allow", "os": {"name": "linux"}}], "value": "-XstartOnFirstThread"},
                  {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"}
                ],
                "jvm": [
                  "-Djava.library.path=${natives_directory}",
                  "-cp", "${classpath}"
                ]
              }
            }"#,
        );
        let dir = Path::new("/tmp/ferrite-test-profile");
        let launch = build_launch_args(
            &v,
            dir,
            Path::new("/tmp/ferrite-test-profile/runtime/versions/1.20.1/1.20.1.jar"),
            &[
                PathBuf::from("/tmp/lib/a.jar"),
                PathBuf::from("/tmp/lib/b.jar"),
            ],
            &offline_auth(),
            Path::new("/usr/bin/java"),
            4096,
            &["-XX:+UseG1GC".to_string()],
        )
        .unwrap();

        assert_eq!(launch.program, PathBuf::from("/usr/bin/java"));
        assert_eq!(launch.working_dir, dir.join("minecraft"));

        // jvm section: template + memory + extras, then -cp + classpath + mainclass
        let args = &launch.args;
        assert!(args.contains(
            &"-Djava.library.path=/tmp/ferrite-test-profile/runtime/natives/1.20.1".to_string()
        ));
        assert!(args.contains(&"-Xmx4096M".to_string()));
        assert!(args.contains(&"-XX:+UseG1GC".to_string()));
        let cp_idx = args.iter().position(|a| a == "-cp").unwrap();
        assert!(args[cp_idx + 1].contains("1.20.1.jar"));
        assert!(args[cp_idx + 1].contains("/tmp/lib/a.jar"));
        let mc_idx = args
            .iter()
            .position(|a| a == "net.minecraft.client.main.Main")
            .expect("main class present");
        assert!(mc_idx > cp_idx);

        // game section
        let username_idx = args
            .iter()
            .position(|a| a == "--username")
            .expect("--username present");
        assert_eq!(args[username_idx + 1], "Steve");
        // os-gated arg included on linux (test runs on linux CI); demo arg never
        assert!(!args.iter().any(|a| a == "--demo"));
        // uuid is the offline-derived simple form
        let uuid_idx = args.iter().position(|a| a == "--uuid").unwrap();
        assert_eq!(
            args[uuid_idx + 1],
            crate::auth::offline_uuid("Steve").as_simple().to_string()
        );
        // no unresolved placeholders leaked
        assert!(!args.iter().any(|a| a.contains("${")));
    }

    #[test]
    fn builds_legacy_launch_args() {
        let v = version_json(
            "legacy",
            r#"{
              "id": "1.12.2",
              "type": "release",
              "assets": "1.12",
              "mainClass": "net.minecraft.client.main.Main",
              "minecraftArguments": "--username ${auth_player_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --gameDir ${game_directory}"
            }"#,
        );
        let launch = build_launch_args(
            &v,
            Path::new("/p"),
            Path::new("/p/client.jar"),
            &[],
            &offline_auth(),
            Path::new("/usr/bin/java"),
            2048,
            &[],
        )
        .unwrap();
        let args = &launch.args;
        assert!(args.contains(&"--username".to_string()));
        let i = args.iter().position(|a| a == "--username").unwrap();
        assert_eq!(args[i + 1], "Steve");
        assert!(args.contains(&"-Xmx2048M".to_string()));
        assert!(args.contains(&"net.minecraft.client.main.Main".to_string()));
    }

    #[test]
    fn missing_main_class_is_an_error() {
        let v = version_json(
            "nomain",
            r#"{"id": "x", "minecraftArguments": "--username ${auth_player_name}"}"#,
        );
        let err = build_launch_args(
            &v,
            Path::new("/p"),
            Path::new("/p/c.jar"),
            &[],
            &offline_auth(),
            Path::new("/usr/bin/java"),
            1024,
            &[],
        );
        assert!(err.is_err());
    }

    #[test]
    fn microsoft_auth_passes_token_and_msa_type() {
        let v = version_json(
            "ms",
            r#"{
              "id": "1.20.1",
              "mainClass": "net.minecraft.client.main.Main",
              "arguments": {"game": ["--username", "${auth_player_name}", "--accessToken", "${auth_access_token}", "--userType", "${user_type}"]}
            }"#,
        );
        let auth = Auth::Microsoft {
            access_token: "tok123".into(),
            profile: crate::auth::MinecraftProfile {
                username: "Alice".into(),
                uuid: uuid::Uuid::nil(),
            },
            refresh_token: None,
            expires_at: None,
        };
        let launch = build_launch_args(
            &v,
            Path::new("/p"),
            Path::new("/p/c.jar"),
            &[],
            &auth,
            Path::new("/usr/bin/java"),
            1024,
            &[],
        )
        .unwrap();
        let args = &launch.args;
        let i = args.iter().position(|a| a == "--accessToken").unwrap();
        assert_eq!(args[i + 1], "tok123");
        let j = args.iter().position(|a| a == "--userType").unwrap();
        assert_eq!(args[j + 1], "msa");
    }
}
