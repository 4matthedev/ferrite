//! Ferrite — native egui UI. Dark theme, fast, minimal, no webviews.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use ferrite_client::auth::Auth;
use ferrite_client::error::{Error, Result};
use ferrite_client::launch;
use ferrite_client::mojang::{self, VersionManifest};
use ferrite_client::msauth::{self, DeviceCodeInfo};
use ferrite_client::profile::{Profile, ProfileStore};
use ferrite_client::runtime;

const LOG_LIMIT: usize = 2000;

/// Pending Microsoft device-code sign-in, shown while the user completes it
/// in a browser. Shared between the UI (display + cancel) and the task.
#[derive(Clone)]
struct SignInState {
    info: DeviceCodeInfo,
    profile_name: String,
    cancel: Arc<AtomicBool>,
}

fn main() -> eframe::Result {
    let store = match ProfileStore::new() {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("Ferrite: cannot open profile store: {e}");
            std::process::exit(1);
        }
    };
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Ferrite: cannot start async runtime: {e}");
            std::process::exit(1);
        }
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ferrite")
            .with_inner_size([1024.0, 680.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Ferrite",
        native_options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(FerriteApp::new(store, rt)))
        }),
    )
}

struct FerriteApp {
    store: Arc<ProfileStore>,
    rt: tokio::runtime::Runtime,
    profiles: Vec<Profile>,
    selected: Option<usize>,
    status: Arc<Mutex<String>>,
    logs: Arc<Mutex<Vec<String>>>,
    busy: Arc<AtomicBool>,
    manifest: Arc<Mutex<Option<VersionManifest>>>,
    manifest_requested: bool,
    version_options: Vec<String>,
    version_choice: String,
    // dialogs
    create_open: bool,
    create_name: String,
    create_username: String,
    create_ms: bool,
    sign_in: Arc<Mutex<Option<SignInState>>>,
    /// Set by the sign-in task when a profile was created, so the UI can refresh + select it.
    created: Arc<Mutex<Option<String>>>,
    delete_target: Option<String>,
    rename_open: bool,
    rename_value: String,
    clone_open: bool,
    clone_value: String,
}

impl FerriteApp {
    fn new(store: Arc<ProfileStore>, rt: tokio::runtime::Runtime) -> Self {
        let profiles = store.list().unwrap_or_default();
        let selected = profiles.first().map(|_| 0);
        let version_choice = profiles
            .first()
            .map(|p| p.minecraft_version.clone())
            .unwrap_or_else(|| "1.20.1".to_string());
        Self {
            store,
            rt,
            profiles,
            selected,
            status: Arc::new(Mutex::new("Ready".into())),
            logs: Arc::new(Mutex::new(Vec::new())),
            busy: Arc::new(AtomicBool::new(false)),
            manifest: Arc::new(Mutex::new(None)),
            manifest_requested: false,
            version_options: Vec::new(),
            version_choice,
            create_open: false,
            create_name: String::new(),
            create_username: String::new(),
            create_ms: false,
            sign_in: Arc::new(Mutex::new(None)),
            created: Arc::new(Mutex::new(None)),
            delete_target: None,
            rename_open: false,
            rename_value: String::new(),
            clone_open: false,
            clone_value: String::new(),
        }
    }

    fn refresh_profiles(&mut self) {
        self.profiles = self.store.list().unwrap_or_default();
        if self.selected.is_some_and(|i| i >= self.profiles.len()) {
            self.selected = None;
        }
    }

    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut s) = self.status.lock() {
            *s = msg.into();
        }
    }

    fn selected_profile(&self) -> Option<&Profile> {
        self.selected.and_then(|i| self.profiles.get(i))
    }

    /// Fetch the Mojang manifest once, in the background.
    fn request_manifest(&mut self) {
        if self.manifest_requested {
            return;
        }
        self.manifest_requested = true;
        let manifest = self.manifest.clone();
        self.rt.spawn(async move {
            match mojang::http_client() {
                Ok(client) => match mojang::fetch_manifest(&client).await {
                    Ok(m) => {
                        if let Ok(mut slot) = manifest.lock() {
                            *slot = Some(m);
                        }
                    }
                    Err(e) => eprintln!("Ferrite: manifest fetch failed: {e}"),
                },
                Err(e) => eprintln!("Ferrite: http client failed: {e}"),
            }
        });
    }

    /// Install (if needed) and launch the selected profile in the background.
    fn launch_selected(&mut self) {
        if self.busy.load(Ordering::Acquire) {
            return;
        }
        let Some(profile) = self.selected_profile().cloned() else {
            return;
        };
        let version_id = self.version_choice.trim().to_string();
        if version_id.is_empty() {
            self.set_status("Pick a Minecraft version first");
            return;
        }
        self.busy.store(true, Ordering::Release);

        let store = self.store.clone();
        let status = self.status.clone();
        let logs = self.logs.clone();
        let busy = self.busy.clone();

        self.rt.spawn(async move {
            let outcome = run_launch(&store, profile, &version_id, &status, &logs).await;
            busy.store(false, Ordering::Release);
            if let Err(e) = outcome {
                push_log(&logs, format!("[ferrite] ERROR: {e}"));
                set_status(&status, format!("Error: {e}"));
            }
        });
    }

    /// Start a Microsoft device-code sign-in for the profile being created.
    /// The task requests the code, publishes it to the UI slot, polls until the
    /// user finishes (or cancels), then creates the profile.
    fn start_ms_create(&mut self) {
        let name = self.create_name.trim().to_string();
        if name.is_empty() {
            self.set_status("Give the profile a name first");
            return;
        }
        let client_id = match msauth::load_client_id() {
            Ok(id) => id,
            Err(e) => {
                self.set_status(format!("Error: {e}"));
                return;
            }
        };
        let version = self.version_choice.clone();
        let store = self.store.clone();
        let status = self.status.clone();
        let logs = self.logs.clone();
        let slot = self.sign_in.clone();
        let created = self.created.clone();
        let cancel = Arc::new(AtomicBool::new(false));

        self.create_open = false;
        self.rt.spawn(async move {
            let (info, secret) = match msauth::start_device_login(&client_id).await {
                Ok(v) => v,
                Err(e) => {
                    set_status(&status, format!("Error: {e}"));
                    return;
                }
            };
            if let Ok(mut g) = slot.lock() {
                *g = Some(SignInState {
                    info: info.clone(),
                    profile_name: name.clone(),
                    cancel: cancel.clone(),
                });
            }
            set_status(&status, "Finish signing in in your browser…");

            let auth = tokio::select! {
                res = msauth::await_device_login(&client_id, &secret, &info) => res,
                _ = cancel_watch(&cancel) => {
                    set_status(&status, "Sign-in cancelled");
                    if let Ok(mut g) = slot.lock() {
                        *g = None;
                    }
                    return;
                }
            };
            if let Ok(mut g) = slot.lock() {
                *g = None;
            }
            let auth = match auth {
                Ok(a) => a,
                Err(e) => {
                    set_status(&status, format!("Sign-in failed: {e}"));
                    return;
                }
            };

            let username = auth.username().to_string();
            if let Err(e) = store.create(&name, &version, auth) {
                set_status(&status, format!("Error: {e}"));
                return;
            }
            push_log(&logs, format!("[ferrite] signed in as {username}"));
            if let Ok(mut g) = created.lock() {
                *g = Some(name);
            }
            set_status(&status, "Signed in — profile ready");
        });
    }
}

/// Resolves when the user cancels (polls the flag every 500 ms — cheap).
async fn cancel_watch(cancel: &Arc<AtomicBool>) {
    loop {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

fn set_status(slot: &Mutex<String>, msg: impl Into<String>) {
    if let Ok(mut s) = slot.lock() {
        *s = msg.into();
    }
}

fn push_log(slot: &Mutex<Vec<String>>, msg: String) {
    if let Ok(mut logs) = slot.lock() {
        logs.push(msg);
        if logs.len() > LOG_LIMIT {
            let excess = logs.len() - LOG_LIMIT;
            logs.drain(..excess);
        }
    }
}

/// Full pipeline: manifest → version JSON → install → assets → classpath → spawn → stream logs.
async fn run_launch(
    store: &ProfileStore,
    mut profile: Profile,
    version_id: &str,
    status: &Arc<Mutex<String>>,
    logs: &Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    // Renew an expired Microsoft token before launching, and persist the result.
    let renew = profile
        .auth
        .ms_refresh_token()
        .map(str::to_string)
        .filter(|_| msauth::needs_refresh(profile.auth.ms_expires_at()));
    if let Some(token) = renew {
        match msauth::load_client_id() {
            Ok(client_id) => match msauth::refresh(&client_id, &token).await {
                Ok(auth) => {
                    profile.auth = auth;
                    if let Err(e) = store.save(&profile) {
                        push_log(logs, format!("[ferrite] could not save renewed token: {e}"));
                    }
                    push_log(logs, "[ferrite] renewed Microsoft token".to_string());
                }
                Err(e) => push_log(
                    logs,
                    format!("[ferrite] token refresh failed ({e}); launching with stored token"),
                ),
            },
            Err(e) => push_log(logs, format!("[ferrite] {e}")),
        }
    }

    set_status(status, "Fetching manifest…");
    let client = mojang::http_client()?;
    let manifest = mojang::fetch_manifest(&client).await?;
    let entry = manifest
        .versions
        .iter()
        .find(|v| v.id == version_id)
        .ok_or_else(|| Error::UnsupportedVersion(version_id.to_string()))?;

    set_status(status, format!("Loading {version_id}…"));
    let version = mojang::fetch_version_json(&client, &entry.url).await?;

    let dir = store.dir(&profile.name);
    set_status(status, "Downloading version files…");
    let client_jar = mojang::install_version(&client, &dir, &version).await?;

    set_status(status, "Downloading assets…");
    let n = mojang::install_assets(&client, &dir, &version).await?;
    push_log(logs, format!("[ferrite] installed {n} asset objects"));

    // classpath: client jar + every library jar on disk (OS-filtered at install)
    let mut jars = vec![client_jar];
    collect_jars(&dir.join("runtime").join("libraries"), &mut jars)?;

    // Java: explicit path wins; otherwise auto-manage a Temurin JDK per version.
    let java = match &profile.jvm.java_path {
        Some(p) => p.clone(),
        None => {
            let major = runtime::java_major_for_version(version_id);
            set_status(status, format!("Preparing Java {major} runtime…"));
            runtime::ensure_runtime(&dir, major)
                .await?
                .to_string_lossy()
                .into_owned()
        }
    };
    set_status(status, "Launching…");
    let args = launch::build_launch_args(
        &version,
        &dir,
        &jars[0],
        &jars[1..],
        &profile.auth,
        Path::new(&java),
        profile.jvm.memory_mb,
        &profile.jvm.extra_args,
    )?;

    let mut cmd = tokio::process::Command::new(&args.program);
    cmd.args(&args.args)
        .current_dir(&args.working_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|e| Error::Launch(format!("{}: {e}", args.program.display())))?;
    push_log(
        logs,
        format!(
            "[ferrite] launched {} as {}",
            profile.name,
            profile.auth.username()
        ),
    );
    set_status(
        status,
        format!(
            "Playing {version_id} as {} — {}",
            profile.name,
            profile.auth.username()
        ),
    );

    let mut child = child;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let logs_out = logs.clone();
    let out_task = tokio::spawn(async move {
        stream_pipe(stdout, &logs_out).await;
    });
    let logs_err = logs.clone();
    let err_task = tokio::spawn(async move {
        stream_pipe(stderr, &logs_err).await;
    });
    let code = child
        .wait()
        .await
        .map_err(|e| Error::Launch(e.to_string()))?;
    let _ = tokio::join!(out_task, err_task);
    push_log(logs, format!("[ferrite] game exited: {code}"));
    set_status(status, "Ready");
    Ok(())
}

/// Drain a pipe line-by-line into the log buffer (best effort, never panics).
async fn stream_pipe(
    pipe: Option<impl tokio::io::AsyncRead + Unpin + Send>,
    logs: &Arc<Mutex<Vec<String>>>,
) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let Some(pipe) = pipe else { return };
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => push_log(logs, line.trim_end().to_string()),
        }
    }
}

fn collect_jars(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_jars(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "jar") {
            out.push(path);
        }
    }
    Ok(())
}

impl eframe::App for FerriteApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.request_manifest();

        // fill version picker once (preferring releases, then snapshots)
        if self.version_options.is_empty() {
            if let Ok(slot) = self.manifest.lock() {
                if let Some(m) = &*slot {
                    let mut ids: Vec<String> = m
                        .versions
                        .iter()
                        .filter(|v| v.kind == "release" || v.kind == "snapshot")
                        .map(|v| v.id.clone())
                        .collect();
                    ids.sort_by(|a, b| b.cmp(a)); // newest first
                    self.version_options = ids;
                }
            }
        }

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(220.0)
            .show(ui, |ui| {
                ui.heading("Ferrite");
                ui.add_space(8.0);
                if ui.button("+ Create profile").clicked() {
                    self.create_open = true;
                }
                ui.separator();

                let mut delete_req = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let profiles = self.profiles.clone();
                    for (i, p) in profiles.iter().enumerate() {
                        let resp = ui.selectable_value(&mut self.selected, Some(i), &p.name);
                        if resp.clicked() {
                            self.version_choice = p.minecraft_version.clone();
                        }
                        if resp.secondary_clicked() {
                            self.clone_open = true;
                            self.clone_value = format!("{}-copy", p.name);
                        }
                    }
                });

                if let Some(i) = self.selected {
                    if let Some(p) = self.profiles.get(i) {
                        ui.separator();
                        if ui.button("Rename…").clicked() {
                            self.rename_open = true;
                            self.rename_value = p.name.clone();
                        }
                        if ui.button("Delete…").clicked() {
                            delete_req = Some(p.name.clone());
                        }
                        ui.separator();
                        ui.small(format!("v{}", p.minecraft_version));
                        ui.small(match &p.auth {
                            Auth::Offline { username, .. } => format!("offline: {username}"),
                            Auth::Microsoft { profile, .. } => {
                                format!("microsoft: {}", profile.username)
                            }
                        });
                    }
                }
                if let Some(name) = delete_req {
                    self.delete_target = Some(name);
                }
            });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            if self.selected.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.label("Create or select a profile to get started.");
                });
                return;
            }
            let Some(profile) = self.selected_profile().cloned() else {
                return;
            };

            ui.heading(format!("Profile: {}", profile.name));
            ui.add_space(6.0);

            // launch row
            ui.horizontal(|ui| {
                ui.label("Version:");
                egui::ComboBox::from_id_salt("version_pick")
                    .selected_text(&self.version_choice)
                    .show_ui(ui, |ui| {
                        for v in &self.version_options {
                            ui.selectable_value(&mut self.version_choice, v.clone(), v);
                        }
                    });
                let busy = self.busy.load(Ordering::Acquire);
                ui.add_enabled_ui(!busy, |ui| {
                    if ui
                        .button(if busy { "Working…" } else { "▶ Launch" })
                        .clicked()
                    {
                        self.launch_selected();
                    }
                });
            });

            ui.separator();
            ui.strong("Settings");
            let mut dirty = false;
            let mut updated = profile.clone();

            // RAM slider
            let mut mb = updated.jvm.memory_mb as i32;
            if ui
                .add(egui::Slider::new(&mut mb, 512..=16_384).suffix(" MB"))
                .changed()
            {
                updated.jvm.memory_mb = mb.max(512) as u32;
                dirty = true;
            }

            // java path
            let mut java = updated.jvm.java_path.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut java)
                        .hint_text("java (blank = auto-managed per version)"),
                )
                .changed()
            {
                updated.jvm.java_path = if java.trim().is_empty() {
                    None
                } else {
                    Some(java.trim().to_string())
                };
                dirty = true;
            }

            // extra JVM args (space separated)
            let mut extra = updated.jvm.extra_args.join(" ");
            if ui
                .add(egui::TextEdit::singleline(&mut extra).hint_text("extra JVM args"))
                .changed()
            {
                updated.jvm.extra_args = extra.split_whitespace().map(|s| s.to_string()).collect();
                dirty = true;
            }

            if dirty {
                if let Err(e) = self.store.save(&updated) {
                    self.set_status(format!("Error: {e}"));
                }
                self.refresh_profiles();
            }

            ui.separator();
            ui.strong("Log");
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if let Ok(logs) = self.logs.lock() {
                        for line in logs.iter() {
                            ui.monospace(line);
                        }
                    }
                });

            let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
            ui.separator();
            ui.label(egui::RichText::new(status).weak());
        });

        // ---- dialogs ----
        if self.create_open {
            let mut open = self.create_open;
            egui::Window::new("Create profile")
                .open(&mut open)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ui.ctx(), |ui| {
                    ui.label("Profile name:");
                    ui.text_edit_singleline(&mut self.create_name);
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.create_ms, false, "Offline (LAN)");
                        ui.radio_value(&mut self.create_ms, true, "Microsoft account");
                    });
                    if !self.create_ms {
                        ui.label("Offline username:");
                        ui.text_edit_singleline(&mut self.create_username);
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .button(if self.create_ms {
                                "Sign in & create"
                            } else {
                                "Create"
                            })
                            .clicked()
                        {
                            if self.create_ms {
                                self.start_ms_create();
                            } else {
                                match Auth::offline(self.create_username.trim()) {
                                    Ok(auth) => match self.store.create(
                                        self.create_name.trim(),
                                        &self.version_choice,
                                        auth,
                                    ) {
                                        Ok(p) => {
                                            self.refresh_profiles();
                                            self.selected =
                                                self.profiles.iter().position(|x| x.name == p.name);
                                            self.create_open = false;
                                        }
                                        Err(e) => self.set_status(format!("Error: {e}")),
                                    },
                                    Err(e) => self.set_status(format!("Error: {e}")),
                                }
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.create_open = false;
                        }
                    });
                });
            if !open {
                self.create_open = false;
            }
        }

        if self.rename_open {
            let mut open = self.rename_open;
            egui::Window::new("Rename profile")
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.text_edit_singleline(&mut self.rename_value);
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() {
                            if let Some(i) = self.selected {
                                let old = self.profiles[i].name.clone();
                                match self.store.rename(&old, self.rename_value.trim()) {
                                    Ok(_) => {
                                        self.refresh_profiles();
                                        self.rename_open = false;
                                    }
                                    Err(e) => self.set_status(format!("Error: {e}")),
                                }
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.rename_open = false;
                        }
                    });
                });
            if !open {
                self.rename_open = false;
            }
        }

        if self.clone_open {
            let mut open = self.clone_open;
            egui::Window::new("Clone profile")
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.text_edit_singleline(&mut self.clone_value);
                    ui.horizontal(|ui| {
                        if ui.button("Clone").clicked() {
                            if let Some(i) = self.selected {
                                let src = self.profiles[i].name.clone();
                                match self.store.clone_profile(&src, self.clone_value.trim()) {
                                    Ok(_) => {
                                        self.refresh_profiles();
                                        self.clone_open = false;
                                    }
                                    Err(e) => self.set_status(format!("Error: {e}")),
                                }
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.clone_open = false;
                        }
                    });
                });
            if !open {
                self.clone_open = false;
            }
        }

        if let Some(name) = self.delete_target.clone() {
            let mut open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            egui::Window::new(format!("Delete \"{name}\"?"))
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label("This permanently deletes the profile and all its data.");
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                    });
                });
            if confirmed {
                match self.store.delete(&name) {
                    Ok(_) => {
                        self.refresh_profiles();
                        self.selected = None;
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                self.delete_target = None;
            } else if cancelled || !open {
                self.delete_target = None;
            }
        }

        // A profile created by the sign-in task: refresh the list and select it.
        let created_name = self.created.lock().ok().and_then(|mut g| g.take());
        if let Some(name) = created_name {
            self.refresh_profiles();
            self.selected = self.profiles.iter().position(|p| p.name == name);
        }

        // Microsoft device-code sign-in in progress.
        if let Some(si) = self.sign_in.lock().ok().and_then(|g| g.clone()) {
            let mut open = true;
            let mut cancelled = false;
            egui::Window::new("Sign in with Microsoft")
                .open(&mut open)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    ui.label(format!("Creating profile \"{}\"…", si.profile_name));
                    ui.add_space(4.0);
                    ui.label("1. Open this page:");
                    ui.hyperlink(si.info.verification_uri.as_str());
                    ui.label("2. Enter this code:");
                    ui.monospace(si.info.user_code.as_str());
                    ui.add_space(6.0);
                    ui.label("Waiting for you to finish signing in…");
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            if cancelled || !open {
                si.cancel.store(true, Ordering::Release);
                if let Ok(mut g) = self.sign_in.lock() {
                    *g = None;
                }
            }
        }
    }
}
