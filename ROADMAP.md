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

- [ ] OAuth 2.0 device code flow (user enters code at microsoft.com/link)
- [ ] Full token chain: Xbox Live authenticate → XSTS authorize → Minecraft `login_with_xbox`
- [ ] Refresh token cached per profile (0600), silent refresh on launch
- [ ] Minecraft profile/UUID fetch (`api.minecraftservices.com/minecraft/profile`)
- [ ] Client ID configurable (no hardcoded secrets), clear setup docs
- [ ] Tag `v0.2.0-alpha.2`

## v0.3.0-alpha.3 — Offline mode & Java runtime management

- [ ] Offline auth mode: UUID derived as vanilla does (MD5 of `OfflinePlayer:<name>`, UUID v3 formatting)
- [ ] Username validation `^[A-Za-z0-9_]{1,16}$`
- [ ] Java runtime auto-management per Minecraft version (Java 8 ≤1.16, Java 17 for 1.17–1.20.4, Java 21 for 1.20.5+)
- [ ] Adoptium API downloads cached in each profile's `runtime/` dir
- [ ] Tag `v0.3.0-alpha.3`

## v0.4.0-beta.1 — Mod loaders & mod manager

- [ ] Fabric loader support via `meta.fabricmc.net`
- [ ] NeoForge loader support via `maven.neoforged.net`
- [ ] Mod manager: install from `.zip`, list, enable/disable
- [ ] Tag `v0.4.0-beta.1`

## v0.5.0-beta.2 — UI polish & crash reporting

- [ ] Version manager + mod loader selectors in main panel
- [ ] Per-profile settings: Java version, RAM slider, JVM args (persisted)
- [ ] In-app log console with stdout/stderr capture
- [ ] Crash report parsing and display
- [ ] Dark theme, minimal fast UI (no webviews)
- [ ] Tag `v0.5.0-beta.2`

## v1.0.0-release — Hardened release

- [ ] Cross-platform builds (Windows/Linux/macOS paths via `dirs`)
- [ ] Full test suite passing, `cargo clippy` clean, `cargo fmt` applied
- [ ] README: logo placeholder, build instructions, screenshots placeholder, MIT license, Legal section
- [ ] Tag `v1.0.0`