//! Ferrite — native launcher UI built with Iced (Elm-style, wgpu-rendered).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::widget::{
    button, center, column, container, image, mouse_area, opaque, pick_list, row, scrollable,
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

/// MISTY-style palette: deep indigo surface, violet accent.
fn ferrite_theme() -> Theme {
    let mut palette = Theme::Dark.palette();
    palette.background = iced::Color::from_rgb(0.075, 0.065, 0.11);
    palette.text = iced::Color::from_rgb(0.92, 0.91, 0.96);
    palette.primary = iced::Color::from_rgb(0.545, 0.361, 0.965);
    palette.success = iced::Color::from_rgb(0.35, 0.78, 0.5);
    palette.danger = iced::Color::from_rgb(0.9, 0.3, 0.3);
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
        iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick)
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

            Message::Launch => {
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
                Task::perform(
                    async move {
                        run_launch(&store, profile, &version_id, &status, &logs)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::LaunchDone,
                )
            }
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
        }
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

impl Ferrite {
    fn view(&self) -> iced::Element<'_, Message> {
        let sidebar = container(scrollable(self.sidebar()).height(Length::Fill))
            .width(260)
            .padding(12);
        let main = container(self.main_panel()).width(Length::Fill).padding(16);
        let body = row![sidebar, vertical_rule(), main].spacing(0);

        let mut layers: Vec<iced::Element<'_, Message>> =
            vec![opaque(container(body).width(Length::Fill).height(Length::Fill))];
        if let Some(si) = &self.sign_in {
            layers.push(self.sign_in_modal(si));
        } else if let Some(dialog) = &self.dialog {
            layers.push(self.dialog_modal(dialog));
        }
        stack(layers).into()
    }

    fn sidebar(&self) -> iced::Element<'_, Message> {
        let mut col = column![
            text("Ferrite").size(24),
            text("profiles").size(12),
            rule_horizontal(),
        ]
        .spacing(8);

        if self.profiles.is_empty() {
            col = col.push(text("No profiles yet").size(13));
        } else {
            let mut list = column![].spacing(4);
            for (i, p) in self.profiles.iter().enumerate() {
                let btn = button(text(format!("{}  ·  {}", p.name, p.minecraft_version)).size(14))
                    .on_press(Message::Select(i))
                    .padding([8, 12])
                    .width(Length::Fill);
                list = list.push(btn);
            }
            col = col.push(list);
        }

        let mut row1 = row![].spacing(6);
        row1 = row1.push(button(text("+ New").size(13)).on_press(Message::OpenCreate));
        if self.selected.is_some() {
            row1 = row1.push(button(text("Rename").size(13)).on_press(Message::Rename));
            col = col.push(rule_horizontal()).push(row1).push(
                row![
                    button(text("Clone").size(13)).on_press(Message::Clone),
                    button(text("Delete").size(13)).on_press(Message::OpenDelete),
                ]
                .spacing(6),
            );
        } else {
            col = col.push(rule_horizontal()).push(row1);
        }
        col.into()
    }

    fn main_panel(&self) -> iced::Element<'_, Message> {
        let mut col = column![].spacing(12).width(Length::Fill);

        // Hero: Minecraft key art with overlay title + version picker + PLAY.
        let version_picker = pick_list(
            self.version_options.clone(),
            Some(self.version_choice.clone()),
            Message::VersionChosen,
        );
        let play = if self.busy {
            button(text("Launching…").size(16))
                .padding([10, 32])
                .style(button::primary)
        } else if self.selected.is_some() {
            button(text("PLAY").size(16))
                .on_press(Message::Launch)
                .padding([10, 32])
                .style(button::primary)
        } else {
            button(text("PLAY").size(16))
                .padding([10, 32])
                .style(button::primary)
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

        if let Some(p) = self.selected_profile() {
            col = col.push(self.settings_section(p));
        }

        let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        col = col.push(text(status).size(13)).push(rule_horizontal());

        let logs: Vec<String> = self.logs.lock().map(|l| l.clone()).unwrap_or_default();
        let mut log_col = column![].spacing(2);
        for line in &logs {
            log_col = log_col.push(text(line.clone()).size(12));
        }
        col = col.push(scrollable(log_col).height(Length::Fill));

        col.into()
    }

    fn settings_section(&self, p: &Profile) -> iced::Element<'_, Message> {
        let ram_label = format!("RAM: {} MB", p.jvm.memory_mb);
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

        column![
            text("Settings").size(16),
            row![text(ram_label).size(13), ram].spacing(8),
            java,
            extra,
        ]
        .spacing(8)
        .into()
    }

    fn sign_in_modal(&self, si: &SignIn) -> iced::Element<'_, Message> {
        let card = column![
            text("Sign in with Microsoft").size(18),
            text(format!("Go to {}", si.info.verification_uri)).size(13),
            text(format!("and enter code: {}", si.info.user_code)).size(20),
            row![
                button(text("Open browser")).on_press(Message::OpenBrowser),
                button(text("Cancel")).on_press(Message::SignInCancel),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .padding(24);

        modal_backdrop(card)
    }

    fn dialog_modal(&self, dialog: &Dialog) -> iced::Element<'_, Message> {
        let card = match dialog {
            Dialog::Create { name, username, microsoft } => column![
                text("New profile").size(18),
                text_input("profile name", name).on_input(Message::DialogName),
                text_input("username", username).on_input(Message::DialogUsername),
                row![
                    button(text(if *microsoft { "○" } else { "●" }).size(16))
                        .on_press(Message::DialogOffline),
                    button(text(if *microsoft { "●" } else { "○" }).size(16))
                        .on_press(Message::DialogMicrosoft(true)),
                ]
                .spacing(4),
                row![
                    text("Offline").size(13),
                    text("Microsoft").size(13),
                ]
                .spacing(30),
                row![
                    button(text("Create")).on_press(Message::CreateProfile),
                    button(text("Cancel")).on_press(Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .padding(24),
            Dialog::Rename { value } => column![
                text("Rename profile").size(18),
                text_input("new name", value).on_input(Message::DialogRename),
                row![
                    button(text("Rename")).on_press(Message::RenameCommit),
                    button(text("Cancel")).on_press(Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .padding(24),
            Dialog::Clone { value } => column![
                text("Clone profile").size(18),
                text_input("new name", value).on_input(Message::DialogClone),
                row![
                    button(text("Clone")).on_press(Message::CloneCommit),
                    button(text("Cancel")).on_press(Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .padding(24),
            Dialog::Delete { name } => column![
                text(format!("Delete profile {name}?")).size(18),
                text("All saves, mods and settings in this profile will be removed. This cannot be undone.")
                    .size(13),
                row![
                    button(text("Delete")).on_press(Message::DeleteConfirm),
                    button(text("Cancel")).on_press(Message::CloseDialog),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .padding(24),
        };
        modal_backdrop(card)
    }
}

fn modal_backdrop<'a>(card: iced::widget::Column<'a, Message>) -> iced::Element<'a, Message> {
    let backdrop = mouse_area(
        container(center(card).width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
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
