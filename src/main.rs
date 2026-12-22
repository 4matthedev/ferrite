//! Ferrite — native launcher UI built with Iced (Elm-style, wgpu-rendered).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::widget::{
    button, column, container, image, mouse_area, opaque, pick_list, progress_bar, row, scrollable,
    slider, stack, text, text_input,
};
use iced::{Alignment, ContentFit, Length, Size, Subscription, Task, Theme};

use ferrite_client::auth::Auth;
use ferrite_client::error::{Error, Result as FerriteResult};
use ferrite_client::launch;
use ferrite_client::mojang;
use ferrite_client::msauth::{self, DeviceCodeInfo};
use ferrite_client::profile::{Profile, ProfileStore};
use ferrite_client::runtime;

const LOG_LIMIT: usize = 2_000;

/// Official Minecraft key art (Mojang artwork), pre-darkened for text overlay.
const HERO_ART: &[u8] = include_bytes!("../assets/hero.jpg");

fn main() -> iced::Result {
    iced::application(Ferrite::boot, Ferrite::update, Ferrite::view)
        .title("Ferrite")
        .window_size(Size::new(1100.0, 700.0))
        .centered()
        .theme(|_: &Ferrite| ferrite_theme())
        .subscription(|_: &Ferrite| Ferrite::subscription())
        .run()
}

/// Dark gaming palette (ui-ux-pro-max): #0F0F23 surface, #7C3AED primary,
/// #E2E8F0 foreground, #EF4444 destructive.
fn ferrite_theme() -> Theme {
    let mut palette = Theme::Dark.palette();
    palette.background = iced::Color::from_rgb(0.039, 0.039, 0.039);
    palette.text = iced::Color::from_rgb(0.980, 0.980, 0.980);
    palette.primary = iced::Color::from_rgb(0.976, 0.451, 0.086);
    palette.success = iced::Color::from_rgb(0.133, 0.773, 0.369);
    palette.danger = iced::Color::from_rgb(0.937, 0.271, 0.271);
    Theme::custom("Ferrite", palette)
}

struct Ferrite {
    store: Arc<ProfileStore>,
    profiles: Vec<Profile>,
    selected: Option<usize>,
    status: Arc<Mutex<String>>,
    logs: Arc<Mutex<Vec<String>>>,
    busy: bool,
    version_options: Vec<String>,
    version_choice: String,
    dialog: Option<Dialog>,
    sign_in: Option<SignIn>,
    /// Profile name pending Microsoft sign-in completion.
    ms_name: String,
    /// Hero art handle, created once (a fresh Handle per frame re-uploads the texture -> flicker).
    hero_art: image::Handle,
    screen: Screen,
    mods: Vec<ModFile>,
    mod_path: String,
    progress: Arc<Mutex<Progress>>,
}

enum Dialog {
    Create {
        name: String,
        username: String,
        microsoft: bool,
    },
    Rename {
        value: String,
    },
    Clone {
        value: String,
    },
    Delete {
        name: String,
    },
}

/// Main navigation screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Play,
    Instances,
    Mods,
    Settings,
    Account,
}

/// A mod file in the selected profile's mods dir.
#[derive(Debug, Clone)]
struct ModFile {
    name: String,
    size: u64,
}

/// Launch progress, shared with the launch task. Phases are fixed steps.
#[derive(Debug, Clone, Default)]
struct Progress {
    phase: usize,
    detail: String,
}

const PHASES: usize = 5;

/// Pending Microsoft device-code sign-in shown while the user completes it.
struct SignIn {
    info: DeviceCodeInfo,
    cancel: Arc<AtomicBool>,
}

/// Outcome of the device-code polling task.
#[derive(Debug, Clone)]
enum SignInResult {
    Cancelled,
    Authenticated(Auth),
    Failed(String),
}

#[derive(Debug, Clone)]
enum Message {
    Tick,
    Manifest(std::result::Result<Vec<String>, String>),
    Select(usize),
    OpenCreate,
    OpenDelete,
    Rename,
    Clone,
    OpenBrowser,
    CloseDialog,
    DialogName(String),
    DialogRename(String),
    DialogClone(String),
    DialogOffline,
    DialogUsername(String),
    DialogMicrosoft(bool),
    CreateProfile,
    RenameCommit,
    CloneCommit,
    DeleteConfirm,
    VersionChosen(String),
    Launch,
    LaunchDone(std::result::Result<(), String>),
    Ram(u32),
    JavaPath(String),
    ExtraArgs(String),
    SignInStarted(std::result::Result<(DeviceCodeInfo, String), String>),
    SignInCancel,
    SignInDone(SignInResult),
    Nav(Screen),
    PlayInstance(usize),
    ModPath(String),
    ModsAdd,
    ModsRemove(String),
    ModsOpenFolder,
    SignOut,
    Key(iced::keyboard::Event),
}

impl Ferrite {
    fn boot() -> (Self, Task<Message>) {
        let store = match ProfileStore::new() {
            Ok(s) => Arc::new(s),
            Err(e) => {
                eprintln!("Ferrite: cannot open profile store: {e}");
                std::process::exit(1);
            }
        };
        let profiles = store.list().unwrap_or_default();
        let selected = profiles.first().map(|_| 0);
        let version_choice = profiles
            .first()
            .map(|p| p.minecraft_version.clone())
            .unwrap_or_else(|| "1.20.1".to_string());
        let app = Self {
            store,
            profiles,
            selected,
            status: Arc::new(Mutex::new("Ready".into())),
            logs: Arc::new(Mutex::new(Vec::new())),
            busy: false,
            version_options: Vec::new(),
            version_choice,
            dialog: None,
            sign_in: None,
            ms_name: String::new(),
            hero_art: image::Handle::from_bytes(HERO_ART),
            screen: Screen::Play,
            mods: Vec::new(),
            mod_path: String::new(),
            progress: Arc::new(Mutex::new(Progress {
                phase: 0,
                detail: String::new(),
            })),
        };
        (app, Task::perform(fetch_manifest(), Message::Manifest))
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

    fn subscription() -> Subscription<Message> {
        Subscription::batch([
            iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick),
            iced::keyboard::listen().map(Message::Key),
        ])
    }

    /// Scan the selected profile's mods dir into state.
    fn scan_mods(&mut self) {
        let mut out = Vec::new();
        if let Some(p) = self.selected_profile() {
            let dir = self.store.dir(&p.name).join("mods");
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let path = e.path();
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if !ext.eq_ignore_ascii_case("zip") && !ext.eq_ignore_ascii_case("jar") {
                        continue;
                    }
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    out.push(ModFile { name, size });
                }
            }
            out.sort_by_key(|a| a.name.to_lowercase());
        }
        self.mods = out;
    }

    /// Build the launch task (shared by the Launch message and the Enter key).
    fn launch_task(&mut self) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        let Some(profile) = self.selected_profile().cloned() else {
            return Task::none();
        };
        let version_id = self.version_choice.trim().to_string();
        if version_id.is_empty() {
            self.set_status("Pick a Minecraft version first");
            return Task::none();
        }
        self.busy = true;
        let store = self.store.clone();
        let status = self.status.clone();
        let logs = self.logs.clone();
        let progress = self.progress.clone();
        Task::perform(
            async move {
                run_launch(&store, profile, &version_id, &status, &logs, &progress)
                    .await
                    .map_err(|e| e.to_string())
            },
            Message::LaunchDone,
        )
    }
}
impl Ferrite {
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => Task::none(),

            Message::Manifest(Ok(ids)) => {
                if self.version_choice.is_empty() || !ids.contains(&self.version_choice) {
                    if let Some(first) = ids.first() {
                        self.version_choice = first.clone();
                    }
                }
                self.version_options = ids;
                Task::none()
            }
            Message::Manifest(Err(e)) => {
                self.set_status(format!("Error: {e}"));
                Task::none()
            }

            Message::Select(i) => {
                self.selected = Some(i);
                if let Some(p) = self.profiles.get(i) {
                    self.version_choice = p.minecraft_version.clone();
                }
                self.dialog = None;
                Task::none()
            }

            Message::OpenCreate => {
                self.dialog = Some(Dialog::Create {
                    name: String::new(),
                    username: String::new(),
                    microsoft: false,
                });
                Task::none()
            }
            Message::CloseDialog => {
                self.dialog = None;
                Task::none()
            }

            Message::Rename => {
                if let Some(name) = self.selected_profile().map(|p| p.name.clone()) {
                    self.dialog = Some(Dialog::Rename { value: name });
                }
                Task::none()
            }
            Message::Clone => {
                if let Some(name) = self.selected_profile().map(|p| p.name.clone()) {
                    self.dialog = Some(Dialog::Clone {
                        value: format!("{name}-copy"),
                    });
                }
                Task::none()
            }
            Message::OpenBrowser => {
                if let Some(si) = &self.sign_in {
                    open_uri(&si.info.verification_uri);
                }
                Task::none()
            }

            Message::DialogName(v) => {
                if let Some(Dialog::Create { name, .. }) = &mut self.dialog {
                    *name = v;
                }
                Task::none()
            }
            Message::DialogRename(v) => {
                if let Some(Dialog::Rename { value }) = &mut self.dialog {
                    *value = v;
                }
                Task::none()
            }
            Message::DialogClone(v) => {
                if let Some(Dialog::Clone { value }) = &mut self.dialog {
                    *value = v;
                }
                Task::none()
            }
            Message::DialogOffline => {
                if let Some(Dialog::Create { microsoft, .. }) = &mut self.dialog {
                    *microsoft = false;
                }
                Task::none()
            }
            Message::OpenDelete => {
                if let Some(name) = self.selected_profile().map(|p| p.name.clone()) {
                    self.dialog = Some(Dialog::Delete { name });
                }
                Task::none()
            }
            Message::DialogUsername(v) => {
                if let Some(Dialog::Create { username, .. }) = &mut self.dialog {
                    *username = v;
                }
                Task::none()
            }
            Message::DialogMicrosoft(ms) => {
                if let Some(Dialog::Create { microsoft, .. }) = &mut self.dialog {
                    *microsoft = ms;
                }
                Task::none()
            }

            Message::CreateProfile => {
                let (name, username, microsoft) = match self.dialog.take() {
                    Some(Dialog::Create {
                        name,
                        username,
                        microsoft,
                    }) => (name, username, microsoft),
                    _ => return Task::none(),
                };
                let name = name.trim().to_string();
                if name.is_empty() {
                    self.set_status("Give the profile a name first");
                    return Task::none();
                }
                if !microsoft {
                    return match Auth::offline(username.trim()) {
                        Ok(auth) => match self.store.create(&name, &self.version_choice, auth) {
                            Ok(p) => {
                                self.refresh_profiles();
                                self.selected = self.profiles.iter().position(|x| x.name == p.name);
                                Task::none()
                            }
                            Err(e) => {
                                self.set_status(format!("Error: {e}"));
                                Task::none()
                            }
                        },
                        Err(e) => {
                            self.set_status(format!("Error: {e}"));
                            Task::none()
                        }
                    };
                }
                match msauth::load_client_id() {
                    Ok(client_id) => {
                        self.ms_name = name;
                        Task::perform(
                            async move {
                                msauth::start_device_login(&client_id)
                                    .await
                                    .map_err(|e| e.to_string())
                            },
                            Message::SignInStarted,
                        )
                    }
                    Err(e) => {
                        self.set_status(format!("Error: {e}"));
                        Task::none()
                    }
                }
            }

            Message::RenameCommit => {
                let value = match &self.dialog {
                    Some(Dialog::Rename { value }) => value.trim().to_string(),
                    _ => return Task::none(),
                };
                let Some(old) = self.selected_profile().map(|p| p.name.clone()) else {
                    return Task::none();
                };
                match self.store.rename(&old, &value) {
                    Ok(p) => {
                        self.dialog = None;
                        self.refresh_profiles();
                        self.selected = self.profiles.iter().position(|x| x.name == p.name);
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                Task::none()
            }

            Message::CloneCommit => {
                let value = match &self.dialog {
                    Some(Dialog::Clone { value }) => value.trim().to_string(),
                    _ => return Task::none(),
                };
                let Some(src) = self.selected_profile().map(|p| p.name.clone()) else {
                    return Task::none();
                };
                match self.store.clone_profile(&src, &value) {
                    Ok(p) => {
                        self.dialog = None;
                        self.refresh_profiles();
                        self.selected = self.profiles.iter().position(|x| x.name == p.name);
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                Task::none()
            }

            Message::DeleteConfirm => {
                let name = match self.dialog.take() {
                    Some(Dialog::Delete { name }) => name,
                    _ => return Task::none(),
                };
                match self.store.delete(&name) {
                    Ok(()) => {
                        self.refresh_profiles();
                        self.selected = None;
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                Task::none()
            }

            Message::VersionChosen(v) => {
                self.version_choice = v;
                Task::none()
            }

            Message::Launch => self.launch_task(),
            Message::LaunchDone(res) => {
                self.busy = false;
                if let Err(e) = res {
                    push_log(&self.logs, format!("[ferrite] ERROR: {e}"));
                    self.set_status(format!("Error: {e}"));
                }
                Task::none()
            }

            Message::Ram(mb) => {
                if let Some(i) = self.selected {
                    self.profiles[i].jvm.memory_mb = mb.max(512);
                    if let Err(e) = self.store.save(&self.profiles[i]) {
                        self.set_status(format!("Error: {e}"));
                    }
                }
                Task::none()
            }
            Message::JavaPath(path) => {
                if let Some(i) = self.selected {
                    self.profiles[i].jvm.java_path = if path.trim().is_empty() {
                        None
                    } else {
                        Some(path.trim().to_string())
                    };
                    if let Err(e) = self.store.save(&self.profiles[i]) {
                        self.set_status(format!("Error: {e}"));
                    }
                }
                Task::none()
            }
            Message::ExtraArgs(args) => {
                if let Some(i) = self.selected {
                    self.profiles[i].jvm.extra_args =
                        args.split_whitespace().map(|s| s.to_string()).collect();
                    if let Err(e) = self.store.save(&self.profiles[i]) {
                        self.set_status(format!("Error: {e}"));
                    }
                }
                Task::none()
            }

            Message::SignInStarted(Ok((info, secret))) => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.sign_in = Some(SignIn {
                    info: info.clone(),
                    cancel: cancel.clone(),
                });
                self.set_status("Finish signing in in your browser…");
                match msauth::load_client_id() {
                    Ok(client_id) => Task::perform(
                        async move {
                            tokio::select! {
                                res = msauth::await_device_login(&client_id, &secret, &info) => {
                                    match res {
                                        Ok(auth) => SignInResult::Authenticated(auth),
                                        Err(e) => SignInResult::Failed(e.to_string()),
                                    }
                                }
                                _ = cancel_watch(&cancel) => SignInResult::Cancelled,
                            }
                        },
                        Message::SignInDone,
                    ),
                    Err(e) => {
                        self.set_status(format!("Error: {e}"));
                        Task::none()
                    }
                }
            }
            Message::SignInStarted(Err(e)) => {
                self.set_status(format!("Error: {e}"));
                Task::none()
            }

            Message::SignInCancel => {
                if let Some(si) = &self.sign_in {
                    si.cancel.store(true, Ordering::Release);
                }
                Task::none()
            }

            Message::SignInDone(SignInResult::Cancelled) => {
                self.sign_in = None;
                self.set_status("Sign-in cancelled");
                Task::none()
            }
            Message::SignInDone(SignInResult::Failed(e)) => {
                self.sign_in = None;
                self.set_status(format!("Sign-in failed: {e}"));
                Task::none()
            }
            Message::SignInDone(SignInResult::Authenticated(auth)) => {
                self.sign_in = None;
                let name = self.ms_name.clone();
                let username = auth.username().to_string();
                match self.store.create(&name, &self.version_choice, auth) {
                    Ok(p) => {
                        self.refresh_profiles();
                        self.selected = self.profiles.iter().position(|x| x.name == p.name);
                        push_log(&self.logs, format!("[ferrite] signed in as {username}"));
                        self.set_status("Signed in — profile ready");
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                Task::none()
            }

            Message::Nav(screen) => {
                self.screen = screen;
                if screen == Screen::Mods {
                    self.scan_mods();
                }
                Task::none()
            }

            Message::PlayInstance(i) => {
                self.selected = Some(i);
                if let Some(p) = self.profiles.get(i) {
                    self.version_choice = p.minecraft_version.clone();
                }
                self.screen = Screen::Play;
                Task::none()
            }

            Message::ModPath(v) => {
                self.mod_path = v;
                Task::none()
            }

            Message::ModsAdd => {
                let path = self.mod_path.trim().to_string();
                if path.is_empty() {
                    self.set_status("Give the path to a mod file first");
                    return Task::none();
                }
                let Some(p) = self.selected_profile() else {
                    self.set_status("Select an instance first");
                    return Task::none();
                };
                let src = PathBuf::from(&path);
                if !src.is_file() {
                    self.set_status(format!("Not a file: {path}"));
                    return Task::none();
                }
                let name = p.name.clone();
                let mods_dir = self.store.dir(&name).join("mods");
                let file_name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match std::fs::create_dir_all(&mods_dir)
                    .and_then(|_| std::fs::copy(&src, mods_dir.join(&file_name)).map(|_| ()))
                {
                    Ok(()) => {
                        self.mod_path.clear();
                        self.scan_mods();
                        self.set_status("Mod added");
                    }
                    Err(e) => self.set_status(format!("Error copying mod: {e}")),
                }
                Task::none()
            }

            Message::ModsRemove(file) => {
                let Some(p) = self.selected_profile() else {
                    return Task::none();
                };
                let path = self.store.dir(&p.name).join("mods").join(&file);
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.scan_mods();
                        self.set_status(format!("Removed {file}"));
                    }
                    Err(e) => self.set_status(format!("Error removing mod: {e}")),
                }
                Task::none()
            }

            Message::ModsOpenFolder => {
                if let Some(p) = self.selected_profile() {
                    let dir = self.store.dir(&p.name).join("mods");
                    let _ = std::fs::create_dir_all(&dir);
                    open_uri(&dir.display().to_string());
                }
                Task::none()
            }

            Message::SignOut => {
                // Drop Microsoft credentials; keep the username as an offline identity
                // (LAN / online-mode=false servers only).
                let Some(p) = self.selected_profile().cloned() else {
                    return Task::none();
                };
                if !matches!(p.auth, Auth::Microsoft { .. }) {
                    return Task::none();
                }
                match Auth::offline(p.auth.username()) {
                    Ok(auth) => {
                        let mut updated = p;
                        updated.auth = auth;
                        match self.store.save(&updated) {
                            Ok(()) => {
                                self.refresh_profiles();
                                self.set_status("Signed out — offline mode");
                            }
                            Err(e) => self.set_status(format!("Error: {e}")),
                        }
                    }
                    Err(e) => self.set_status(format!("Error: {e}")),
                }
                Task::none()
            }

            Message::Key(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                use iced::keyboard::{key::Named, Key, Modifiers};
                if modifiers.contains(Modifiers::CTRL) {
                    match &key {
                        Key::Character(c) if c.eq_ignore_ascii_case("n") => {
                            return self.update(Message::OpenCreate);
                        }
                        Key::Character(c) => match c.as_str() {
                            "1" => self.screen = Screen::Play,
                            "2" => self.screen = Screen::Instances,
                            "3" => self.screen = Screen::Mods,
                            "4" => self.screen = Screen::Settings,
                            "5" => self.screen = Screen::Account,
                            _ => {}
                        },
                        _ => {}
                    }
                    return Task::none();
                }
                match key {
                    Key::Named(Named::Enter) => return self.launch_task(),
                    Key::Named(Named::Escape) => {
                        self.dialog = None;
                        return Task::none();
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::Key(_) => Task::none(),
        }
    }
}

fn set_progress(slot: &Arc<Mutex<Progress>>, phase: usize, detail: impl Into<String>) {
    if let Ok(mut p) = slot.lock() {
        p.phase = phase;
        p.detail = detail.into();
    }
}

fn set_status(slot: &Arc<Mutex<String>>, msg: impl Into<String>) {
    if let Ok(mut s) = slot.lock() {
        *s = msg.into();
    }
}

fn push_log(slot: &Arc<Mutex<Vec<String>>>, msg: String) {
    if let Ok(mut logs) = slot.lock() {
        logs.push(msg);
        if logs.len() > LOG_LIMIT {
            let excess = logs.len() - LOG_LIMIT;
            logs.drain(..excess);
        }
    }
}

async fn fetch_manifest() -> std::result::Result<Vec<String>, String> {
    let client = mojang::http_client().map_err(|e| e.to_string())?;
    let manifest = mojang::fetch_manifest(&client)
        .await
        .map_err(|e| e.to_string())?;
    Ok(manifest
        .versions
        .iter()
        .filter(|v| v.kind == "release" || v.kind == "snapshot")
        .map(|v| v.id.clone())
        .collect())
}

/// Resolves when the user cancels (polls the flag every 500 ms — cheap).
async fn cancel_watch(cancel: &Arc<AtomicBool>) {
    loop {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Open a URL in the system browser (best effort).
fn open_uri(uri: &str) {
    let mut cmd = std::process::Command::new(match std::env::consts::OS {
        "macos" => "open",
        "windows" => "cmd",
        _ => "xdg-open",
    });
    if std::env::consts::OS == "windows" {
        cmd.arg("/C").arg("start").arg("").arg(uri);
    } else {
        cmd.arg(uri);
    }
    let _ = cmd.spawn();
}

async fn run_launch(
    store: &ProfileStore,
    mut profile: Profile,
    version_id: &str,
    status: &Arc<Mutex<String>>,
    logs: &Arc<Mutex<Vec<String>>>,
    progress: &Arc<Mutex<Progress>>,
) -> FerriteResult<()> {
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
    set_progress(progress, 1, "Fetching version manifest…");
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
    set_progress(progress, 2, "Downloading version files…");
    let client_jar = mojang::install_version(&client, &dir, &version).await?;

    set_status(status, "Downloading assets…");
    set_progress(progress, 3, "Downloading assets…");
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
            set_progress(progress, 4, format!("Preparing Java {major} runtime…"));
            runtime::ensure_runtime(&dir, major)
                .await?
                .to_string_lossy()
                .into_owned()
        }
    };
    set_status(status, "Launching…");
    set_progress(progress, 5, "Launching…");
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

fn collect_jars(dir: &Path, out: &mut Vec<PathBuf>) -> FerriteResult<()> {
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

// ---------------------------------------------------------------------------
// Design system: charcoal layers, hairline borders, one violet accent.
// ---------------------------------------------------------------------------

fn raised() -> iced::Color {
    iced::Color::from_rgb(0.078, 0.078, 0.078)
}
fn hairline() -> iced::Color {
    iced::Color::from_rgb(0.149, 0.149, 0.149)
}
fn accent() -> iced::Color {
    iced::Color::from_rgb(0.976, 0.451, 0.086)
}
fn accent_hover() -> iced::Color {
    iced::Color::from_rgb(0.984, 0.573, 0.235)
}
fn accent_pressed() -> iced::Color {
    iced::Color::from_rgb(0.918, 0.345, 0.047)
}
fn primary_text() -> iced::Color {
    iced::Color::from_rgb(0.980, 0.980, 0.980)
}
fn secondary_text() -> iced::Color {
    iced::Color::from_rgb(0.639, 0.639, 0.639)
}
fn danger() -> iced::Color {
    iced::Color::from_rgb(0.937, 0.271, 0.271)
}
fn muted() -> iced::Color {
    iced::Color::from_rgb(0.110, 0.110, 0.110)
}

fn primary_button(label: String, msg: Option<Message>) -> iced::Element<'static, Message> {
    let mut b = button(text(label).size(14))
        .padding([9, 22])
        .style(|_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(match status {
                button::Status::Hovered => accent_hover(),
                button::Status::Pressed => accent_pressed(),
                button::Status::Disabled => iced::Color::from_rgb(0.110, 0.110, 0.110),
                button::Status::Active => accent(),
            })),
            text_color: if matches!(status, button::Status::Disabled) {
                secondary_text()
            } else {
                iced::Color::from_rgb(0.039, 0.039, 0.039)
            },
            border: iced::Border {
                radius: 10.0.into(),
                width: 0.0_f32,
                color: iced::Color::TRANSPARENT,
            },
            ..Default::default()
        });
    if let Some(m) = msg {
        b = b.on_press(m);
    }
    b.into()
}

fn ghost_button(label: String, msg: Message) -> iced::Element<'static, Message> {
    button(text(label).size(13))
        .on_press(msg)
        .padding([7, 14])
        .style(|_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(match status {
                button::Status::Hovered => muted(),
                button::Status::Pressed => iced::Color::from_rgb(0.063, 0.063, 0.063),
                _ => iced::Color::TRANSPARENT,
            })),
            text_color: primary_text(),
            border: iced::Border {
                radius: 10.0.into(),
                width: 1.0_f32,
                color: hairline(),
            },
            ..Default::default()
        })
        .into()
}

fn danger_button(label: String, msg: Message) -> iced::Element<'static, Message> {
    button(text(label).size(13))
        .on_press(msg)
        .padding([7, 14])
        .style(|_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(match status {
                button::Status::Hovered => iced::Color::from_rgba(0.9, 0.32, 0.32, 0.16),
                button::Status::Pressed => iced::Color::from_rgba(0.9, 0.32, 0.32, 0.24),
                _ => iced::Color::TRANSPARENT,
            })),
            text_color: danger(),
            border: iced::Border {
                radius: 10.0.into(),
                width: 1.0_f32,
                color: iced::Color::from_rgba(0.9, 0.32, 0.32, 0.35),
            },
            ..Default::default()
        })
        .into()
}

/// Layered card: raised surface + hairline border + rounded corners.
fn card<'a>(
    content: iced::widget::Column<'a, Message>,
    highlight: bool,
) -> iced::widget::Container<'a, Message> {
    container(content)
        .padding(16)
        .width(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(raised())),
            border: iced::Border {
                radius: 12.0.into(),
                width: 1.0_f32,
                color: if highlight { accent() } else { hairline() },
            },
            ..Default::default()
        })
}

fn screen_title(label: String) -> iced::Element<'static, Message> {
    text(label).size(24).into()
}

fn empty_state(label: String) -> iced::Element<'static, Message> {
    text(label).size(13).into()
}

impl Ferrite {
    fn view(&self) -> iced::Element<'_, Message> {
        let nav = container(self.nav_panel()).width(220).height(Length::Fill);
        let main = container(self.screen_view())
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(20);
        let body = row![nav, vertical_rule(), main].spacing(0);

        let mut layers: Vec<iced::Element<'_, Message>> = vec![opaque(
            container(body).width(Length::Fill).height(Length::Fill),
        )];
        if let Some(si) = &self.sign_in {
            layers.push(self.sign_in_modal(si));
        } else if let Some(dialog) = &self.dialog {
            layers.push(self.dialog_modal(dialog));
        }
        stack(layers).into()
    }

    fn nav_button(
        &self,
        label: String,
        glyph: String,
        screen: Screen,
    ) -> iced::Element<'static, Message> {
        let active = self.screen == screen;
        button(row![text(glyph.to_string()).size(14), text(label).size(14)].spacing(10))
            .width(Length::Fill)
            .padding([9, 12])
            .on_press(Message::Nav(screen))
            .style(move |_theme: &Theme, status| button::Style {
                background: Some(iced::Background::Color(match status {
                    button::Status::Hovered => muted(),
                    button::Status::Pressed => iced::Color::from_rgb(0.078, 0.078, 0.078),
                    _ => {
                        if active {
                            accent()
                        } else {
                            iced::Color::TRANSPARENT
                        }
                    }
                })),
                text_color: if active {
                    iced::Color::from_rgb(0.039, 0.039, 0.039)
                } else {
                    secondary_text()
                },
                border: iced::Border {
                    radius: 8.0.into(),
                    width: 0.0_f32,
                    color: iced::Color::TRANSPARENT,
                },
                ..Default::default()
            })
            .into()
    }

    fn nav_panel(&self) -> iced::Element<'_, Message> {
        let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        let col = column![
            text("FERRITE").size(17),
            text("minecraft client").size(11),
            rule_horizontal(),
            self.nav_button("Play".to_string(), "\u{25B6}".to_string(), Screen::Play),
            self.nav_button(
                "Instances".to_string(),
                "\u{25A3}".to_string(),
                Screen::Instances
            ),
            self.nav_button("Mods".to_string(), "\u{2726}".to_string(), Screen::Mods),
            self.nav_button(
                "Settings".to_string(),
                "\u{2699}".to_string(),
                Screen::Settings
            ),
            self.nav_button(
                "Account".to_string(),
                "\u{25C9}".to_string(),
                Screen::Account
            ),
            iced::widget::space::vertical(),
            rule_horizontal(),
            text(status).size(11),
            text("Ctrl+1\u{2013}5 screens  \u{00B7}  Ctrl+N new").size(10),
        ]
        .spacing(6)
        .padding([16, 12]);
        col.into()
    }

    fn screen_view(&self) -> iced::Element<'_, Message> {
        match self.screen {
            Screen::Play => self.play_screen(),
            Screen::Instances => self.instances_screen(),
            Screen::Mods => self.mods_screen(),
            Screen::Settings => self.settings_screen(),
            Screen::Account => self.account_screen(),
        }
    }

    fn play_screen(&self) -> iced::Element<'_, Message> {
        let mut col = column![].spacing(16).width(Length::Fill);

        // Hero: official key art with version picker + PLAY.
        let version_picker = pick_list(
            self.version_options.clone(),
            Some(self.version_choice.clone()),
            Message::VersionChosen,
        );
        let play = if self.busy {
            primary_button("Launching\u{2026}".to_string(), None)
        } else if self.selected.is_some() {
            primary_button("PLAY".to_string(), Some(Message::Launch))
        } else {
            primary_button("PLAY".to_string(), None)
        };
        let hero_overlay = container(
            column![
                iced::widget::space::vertical(),
                text("MINECRAFT").size(13),
                text(self.version_choice.clone()).size(34),
                row![version_picker, play]
                    .spacing(10)
                    .align_y(Alignment::Center),
            ]
            .spacing(10)
            .padding(24),
        )
        .width(Length::Fill)
        .height(Length::Fill);
        let hero = stack![
            image(self.hero_art.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Cover),
            hero_overlay,
        ]
        .width(Length::Fill);
        col = col.push(container(hero).width(Length::Fill).height(300));

        // Progress: segmented bar with phase detail while launching.
        let progress = self.progress.lock().map(|p| p.clone()).unwrap_or_default();
        if self.busy || progress.phase > 0 {
            let detail = if progress.detail.is_empty() {
                "Ready".to_string()
            } else {
                progress.detail.clone()
            };
            let bar = column![
                row![
                    text(detail).size(13),
                    iced::widget::space::horizontal().width(Length::Fill),
                    text(format!("{}/{}", progress.phase.min(PHASES), PHASES)).size(12),
                ]
                .spacing(8),
                container(progress_bar(0.0..=PHASES as f32, progress.phase as f32))
                    .width(Length::Fill),
            ]
            .spacing(8);
            col = col.push(card(bar, false));
        }

        // Log console.
        let logs: Vec<String> = self.logs.lock().map(|l| l.clone()).unwrap_or_default();
        let mut log_col = column![].spacing(2);
        if logs.is_empty() {
            log_col = log_col.push(
                text("No output yet — launch an instance to see logs.")
                    .size(13)
                    .color(secondary_text()),
            );
        }
        for line in &logs {
            log_col = log_col.push(text(line.clone()).size(12));
        }
        col = col.push(card(
            column![scrollable(log_col).height(Length::Fill)],
            false,
        ));

        col.into()
    }
}

impl Ferrite {
    fn instances_screen(&self) -> iced::Element<'_, Message> {
        let header = row![
            screen_title("Instances".to_string()),
            iced::widget::space::horizontal().width(Length::Fill),
            primary_button("+ New Instance".to_string(), Some(Message::OpenCreate)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut col = column![header].spacing(16).width(Length::Fill);

        if self.profiles.is_empty() {
            col = col.push(card(
                column![empty_state(
                    "No instances yet — create one to start playing".to_string()
                )],
                false,
            ));
        } else {
            let mut cards = column![].spacing(10).width(Length::Fill);
            for (i, p) in self.profiles.iter().enumerate() {
                let selected = self.selected == Some(i);
                let auth_label = match &p.auth {
                    Auth::Microsoft { .. } => "Microsoft",
                    Auth::Offline { .. } => "Offline (LAN)",
                };
                let java = p
                    .jvm
                    .java_path
                    .as_deref()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "auto Java".to_string());
                let meta = format!(
                    "{}  ·  {} MB  ·  {}",
                    p.minecraft_version, p.jvm.memory_mb, java
                );
                let actions = row![
                    primary_button("Play".to_string(), Some(Message::PlayInstance(i))),
                    ghost_button("Rename".to_string(), Message::Rename),
                    ghost_button("Clone".to_string(), Message::Clone),
                    danger_button("Delete".to_string(), Message::OpenDelete),
                ]
                .spacing(8);
                cards = cards.push(card(
                    column![
                        row![
                            ghost_button(p.name.clone(), Message::Select(i)),
                            iced::widget::space::horizontal().width(Length::Fill),
                            text(auth_label).size(11),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        text(meta).size(12),
                        actions,
                    ]
                    .spacing(10),
                    selected,
                ));
            }
            col = col.push(cards);
        }
        col.into()
    }

    fn mods_screen(&self) -> iced::Element<'_, Message> {
        let mut col = column![].spacing(16).width(Length::Fill);
        col = col.push(
            row![
                screen_title("Mods".to_string()),
                iced::widget::space::horizontal().width(Length::Fill)
            ]
            .align_y(Alignment::Center),
        );

        match self.selected_profile() {
            None => {
                col = col.push(card(
                    column![empty_state("Select an instance first".to_string())],
                    false,
                ))
            }
            Some(_p) => {
                let add_row = row![
                    text_input("path to a .zip or .jar mod file", &self.mod_path)
                        .on_input(Message::ModPath)
                        .width(Length::Fill),
                    primary_button("Add".to_string(), Some(Message::ModsAdd)),
                    ghost_button("Open folder".to_string(), Message::ModsOpenFolder),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                col = col.push(card(column![add_row].spacing(0), false));

                if self.mods.is_empty() {
                    col = col.push(card(
                        column![empty_state(
                            "No mods installed — loader support comes in a later release"
                                .to_string()
                        )],
                        false,
                    ));
                } else {
                    let mut list = column![].spacing(6).width(Length::Fill);
                    for m in &self.mods {
                        let kb = m.size / 1024;
                        list = list.push(
                            row![
                                text(m.name.clone()).size(13),
                                iced::widget::space::horizontal().width(Length::Fill),
                                text(format!("{} KB", kb)).size(12),
                                danger_button(
                                    "Remove".to_string(),
                                    Message::ModsRemove(m.name.clone())
                                ),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        );
                    }
                    col = col.push(card(column![list].spacing(6), false));
                }
            }
        }
        col.into()
    }
}

impl Ferrite {
    fn settings_screen(&self) -> iced::Element<'_, Message> {
        let mut col = column![].spacing(16).width(Length::Fill);
        col = col.push(screen_title("Settings".to_string()));

        match self.selected_profile() {
            None => {
                col = col.push(card(
                    column![empty_state("Select an instance first".to_string())],
                    false,
                ))
            }
            Some(p) => {
                let ram_label = format!("RAM  ·  {} MB", p.jvm.memory_mb);
                let ram = slider(512u32..=16_384, p.jvm.memory_mb, Message::Ram)
                    .step(512u32)
                    .width(Length::Fill);
                let java = text_input(
                    "java (blank = auto-managed per version)",
                    p.jvm.java_path.as_deref().unwrap_or(""),
                )
                .on_input(Message::JavaPath);
                let extra = text_input(
                    "extra JVM args (space separated)",
                    &p.jvm.extra_args.join(" "),
                )
                .on_input(Message::ExtraArgs);
                let dir = self.store.dir(&p.name).display().to_string();
                col = col.push(card(
                    column![
                        row![text(ram_label).size(13), ram]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        java,
                        extra,
                        text(format!("Profile folder: {dir}")).size(11),
                    ]
                    .spacing(12),
                    false,
                ));
            }
        }
        col.into()
    }

    fn account_screen(&self) -> iced::Element<'_, Message> {
        let mut col = column![].spacing(16).width(Length::Fill);
        col = col.push(screen_title("Account".to_string()));

        match self.selected_profile() {
            None => {
                col = col.push(card(
                    column![empty_state("Select an instance first".to_string())],
                    false,
                ))
            }
            Some(p) => {
                let mut rows = column![].spacing(10);
                rows = rows.push(text(p.auth.username()).size(20));
                match &p.auth {
                    Auth::Microsoft { expires_at, .. } => {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let expiry = match expires_at {
                            Some(ts) if ts > &now => {
                                let hours = (ts - now) / 3600;
                                format!("Microsoft account  ·  session valid ~{hours}h")
                            }
                            Some(_) => {
                                "Microsoft account  ·  session expired (refreshes on launch)"
                                    .to_string()
                            }
                            None => "Microsoft account".to_string(),
                        };
                        rows = rows.push(text(expiry).size(13));
                        rows = rows.push(
                            row![danger_button("Sign out".to_string(), Message::SignOut),]
                                .spacing(8),
                        );
                        rows = rows.push(
                            text("Signing out keeps your username for LAN play (online-mode=false servers only).")
                                .size(11),
                        );
                    }
                    Auth::Offline { .. } => {
                        rows = rows.push(text("Offline account  ·  LAN play only").size(13));
                        rows = rows.push(
                            text("Offline mode exists solely for LAN play and servers with online-mode=false. No session stealing, no token generation.")
                                .size(11),
                        );
                    }
                }
                rows = rows.push(text(format!("UUID: {}", p.auth.uuid())).size(11));
                col = col.push(card(rows, false));
            }
        }
        col.into()
    }

    fn sign_in_modal(&self, si: &SignIn) -> iced::Element<'_, Message> {
        let card = column![
            text("Sign in with Microsoft").size(18),
            text(si.info.verification_uri.clone()).size(13),
            text(format!("and enter code: {}", si.info.user_code)).size(22),
            row![
                primary_button("Open browser".to_string(), Some(Message::OpenBrowser)),
                ghost_button("Cancel".to_string(), Message::SignInCancel),
            ]
            .spacing(8),
        ]
        .spacing(14)
        .padding(24)
        .max_width(440);
        modal_backdrop(card)
    }

    fn dialog_modal(&self, dialog: &Dialog) -> iced::Element<'_, Message> {
        let card = match dialog {
            Dialog::Create {
                name,
                username,
                microsoft,
            } => column![
                text("New Instance").size(18),
                text_input("instance name", name).on_input(Message::DialogName),
                text_input("username", username).on_input(Message::DialogUsername),
                row![
                    ghost_button(
                        if *microsoft { "\u{25CB} Offline".to_string() } else { "\u{25CF} Offline".to_string() },
                        Message::DialogOffline,
                    ),
                    ghost_button(
                        if *microsoft { "\u{25CF} Microsoft".to_string() } else { "\u{25CB} Microsoft".to_string() },
                        Message::DialogMicrosoft(true),
                    ),
                ]
                .spacing(8),
                row![
                    primary_button("Create".to_string(), Some(Message::CreateProfile)),
                    ghost_button("Cancel".to_string(), Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .padding(24)
            .max_width(440),
            Dialog::Rename { value } => column![
                text("Rename Instance").size(18),
                text_input("new name", value).on_input(Message::DialogRename),
                row![
                    primary_button("Rename".to_string(), Some(Message::RenameCommit)),
                    ghost_button("Cancel".to_string(), Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .padding(24)
            .max_width(440),
            Dialog::Clone { value } => column![
                text("Clone Instance").size(18),
                text_input("new name", value).on_input(Message::DialogClone),
                row![
                    primary_button("Clone".to_string(), Some(Message::CloneCommit)),
                    ghost_button("Cancel".to_string(), Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .padding(24)
            .max_width(440),
            Dialog::Delete { name } => column![
                text(format!("Delete instance {name}?")).size(18),
                text("All saves, mods and settings in this instance will be removed. This cannot be undone.")
                    .size(13),
                row![
                    danger_button("Delete".to_string(), Message::DeleteConfirm),
                    ghost_button("Cancel".to_string(), Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .padding(24)
            .max_width(440),
        };
        modal_backdrop(card)
    }
}

fn modal_backdrop<'a>(card: iced::widget::Column<'a, Message>) -> iced::Element<'a, Message> {
    let panel = container(card)
        .width(Length::Shrink)
        .height(Length::Shrink)
        .style(move |_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(raised())),
            border: iced::Border {
                radius: 12.0.into(),
                width: 1.0_f32,
                color: hairline(),
            },
            ..Default::default()
        });
    let backdrop = mouse_area(
        container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center)
            .style(move |_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(iced::Color::from_rgba(
                    0.0, 0.0, 0.0, 0.65,
                ))),
                ..Default::default()
            }),
    )
    .on_press(Message::CloseDialog);
    opaque(backdrop)
}

fn rule_horizontal() -> iced::Element<'static, Message> {
    iced::widget::rule::horizontal(1.0).into()
}

fn vertical_rule() -> iced::Element<'static, Message> {
    iced::widget::rule::vertical(1.0).into()
}
