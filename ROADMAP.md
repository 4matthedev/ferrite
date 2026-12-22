# Ferrite Roadmap

Ferrite is a native, blazing-fast Minecraft launcher/client written in Rust with fully isolated profiles.
Versioning: Semantic Versioning with pre-release tags (`0.x.y-alpha.n`, `0.x.y-beta.n`, `x.y.z` for releases).
The single source of truth for the version is `Cargo.toml`; every milestone is marked with a git tag.

## v0.1.0-alpha.1 — Skeleton & vanilla launch

- [x] Project scaffold (single crate `ferrite-client`, binary `ferrite`, tokio + egui/eframe + reqwest/rustls)
- [x] Profile isolation: `<app_data>/ferrite/profiles/<name>/{minecraft,saves,mods,config,runtime,profile.json}`
- [x] Profile CRUD: create, clone, rename, delete (with confirmation)
- [x] Mojang version manifest parsing (`piston-meta.mojang.com`)
- [x] Version + library download with SHA1 verification, LWJGL natives extraction, asset index
- [x] Vanilla launch pipeline (JVM args from version JSON, subprocess, log capture)
- [x] Minimal egui UI: profile sidebar + launch button
- [x] Tests: offline UUID derivation, manifest parsing, launch-arg construction
- [x] GitHub repo created, initial push, tag `v0.1.0-alpha.1`

## v0.2.0-alpha.2 — Microsoft authentication

- [x] OAuth 2.0 device code flow (user enters code at microsoft.com/link)
- [x] Full token chain: Xbox Live authenticate → XSTS authorize → Minecraft `login_with_xbox`
- [x] Refresh token cached per profile (0600), silent refresh on launch
- [x] Minecraft profile/UUID fetch (`api.minecraftservices.com/minecraft/profile`)
- [x] Client ID configurable (no hardcoded secrets), clear setup docs
- [x] Tag `v0.2.0-alpha.2`

## v0.3.0-alpha.3 — Offline mode & Java runtime management

- [x] Offline auth mode: UUID derived as vanilla does (MD5 of `OfflinePlayer:<name>`, UUID v3 formatting)
- [x] Username validation `^[A-Za-z0-9_]{1,16}$`
- [x] Java runtime auto-management per Minecraft version (Java 8 ≤1.16, Java 17 for 1.17–1.20.4, Java 21 for 1.20.5+)
- [x] Adoptium API downloads cached in each profile's `runtime/` dir
- [x] Tag `v0.3.0-alpha.3`

## v0.4.0-beta.1 — Modern UI (Iced)

- [x] UI rewritten on Iced 0.14 (Elm-style, wgpu-rendered) replacing egui/eframe
- [x] MISTY-inspired dark indigo/violet theme with official Minecraft key art hero banner
- [x] Profile sidebar (select/new/rename/clone/delete with confirmation)
- [x] Version picker (releases + snapshots from the Mojang manifest)
- [x] Per-profile settings: RAM slider, Java path, extra JVM args (persisted)
- [x] Live log console (stdout/stderr capture, 2s buffer)
- [x] Microsoft device-code sign-in modal wired through the full auth chain
- [x] `cargo clippy` clean, `cargo fmt`, 30 tests passing
- [x] Tag `v0.4.0-beta.1`

## v0.5.0-beta.2 — Premium Client UI

- [x] Multi-screen layout: Play / Instances / Mods / Settings / Account with left nav sidebar
- [x] Design system from `ui-ux-pro-max` skill: dark gaming palette (#0F0F23 surface, #1E1C35 cards, #7C3AED primary, #EF4444 destructive), layered surfaces, hairline borders, 10px card radii
- [x] Solid-primary nav pills with hover/pressed states; keyboard hints footer
- [x] Instances screen: selectable cards with Play/Rename/Clone/Delete; centered modal dialogs with dimmed backdrop
- [x] Mods screen: add mod files by path, list/remove, open mods folder (loader support deferred)
- [x] Settings screen: RAM slider, Java path, extra JVM args, profile folder path
- [x] Account screen: auth type, session expiry, UUID, sign-out (keeps username for LAN play)
- [x] Launch progress indicator: 5 phases (manifest, version files, assets, Java, launching)
- [x] Keyboard navigation: Ctrl+1..5 screens, Ctrl+N new instance, Enter launch, Esc close
- [x] `cargo clippy` clean, `cargo fmt`, 30 tests passing; zero-flicker verified
- [x] Tag `v0.5.0-beta.2`

## v0.5.1 — Black & Orange Identity

- [x] Palette rebuild on near-black (#0A0A0A) with single orange accent (#F97316), Swiss-minimalist discipline: solid hairline borders, no shadows, one accent only
- [x] On-primary contrast fixed: black text on orange (7.5:1) for buttons and nav pill
- [x] Solid orange nav pill with black text; neutral hover/pressed surfaces; 12px card radii, 10px button radii
- [x] Log console empty state ("No output yet")
- [x] All five screens + dialogs re-verified on-screen; clippy clean, fmt, 30 tests
- [x] Tag `v0.5.1`

## v0.6.0-beta.3 — Mod loaders & mod manager

- [ ] Fabric loader support via `meta.fabricmc.net`
- [ ] NeoForge loader support via `maven.neoforged.net`
- [ ] Mod manager: install from `.zip`, list, enable/disable
- [ ] Tag `v0.6.0-beta.3`

## v0.7.0-beta.4 — Polish & crash reporting

- [ ] Crash report parsing and display
- [ ] Per-version artwork and remaining UI refinement
- [ ] Tag `v0.7.0-beta.4`

## v1.0.0-release — Hardened release

- [ ] Cross-platform builds (Windows/Linux/macOS paths via `dirs`)
- [ ] Full test suite passing, `cargo clippy` clean, `cargo fmt` applied
- [ ] README: logo placeholder, build instructions, screenshots placeholder, MIT license, Legal section
- [ ] Tag `v1.0.0`