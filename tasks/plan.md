# Implementation Plan: Modern UI rewrite (egui → Iced)

Source spec: user request "make a very good ui … use a proper ui library to make a modern new ui" (2026-12-22)

## Overview

Replace the egui/eframe UI layer with Iced 0.14 (pure-Rust, wgpu-rendered, MIT/Apache).
All backend logic (profiles, auth, Mojang downloads, runtime management, launch pipeline)
is untouched — only `src/main.rs` (UI) changes plus Cargo.toml deps and docs.

## Architecture Decisions

- **Iced 0.14.0** (latest stable). Feature `tokio` → Iced's executor is tokio-based, so the
  existing async pipeline (reqwest, tokio::process) runs inside `Task::perform` unchanged.
- **No new backend code.** `run_launch` moves from main.rs into the new UI file as-is
  (it takes `&ProfileStore`, profile, version, status/logs handles — all reusable).
- **Live logs**: keep `Arc<Mutex<Vec<String>>>` log buffer shared with launch task;
  `iced::time::every(500ms)` subscription refreshes the view (same pattern as egui version).
- **Dialogs**: modal via `stack!` + `opaque` + `mouse_area` backdrop (official modal example pattern).
- **Theme**: custom dark palette (Seed-based `Theme::custom`) with one accent color;
  monospace log console; consistent spacing. No new features — parity with the egui UI.
- ROADMAP renumber: v0.4.0-beta.1 = Modern UI (this); Fabric/NeoForge → v0.5.0-beta.2;
  polish (crash parsing, settings persistence) → v0.6.0-beta.3; v1.0.0 unchanged.

## Task List

### Phase 1: Foundation
- [ ] Task 1: Swap deps (drop egui/eframe, add iced 0.14 + tokio feature); minimal Program window boots on :0.
- Checkpoint: window renders, app quits cleanly.

### Phase 2: Core UI (parity)
- [ ] Task 2: Sidebar (profile list, CRUD dialogs), launch row (version pick_list + Launch), settings (RAM, java path, JVM args), log console.
- Checkpoint: create offline profile → launch 1.20.1 end-to-end (download + Java 17 + game start).

### Phase 3: Microsoft auth UI
- [ ] Task 3: Sign-in modal (device code display, cancel), wire `msauth` through Task::perform.
- Checkpoint: missing-client-id error path renders; flow compiles.

### Phase 4: Modern styling pass
- [ ] Task 4: Custom dark palette, typography, spacing, badges, disabled states.
- Checkpoint: screenshot review.

### Checkpoint: Complete
- [ ] Task 5: ROADMAP renumber, README update (Iced), Cargo version 0.4.0-beta.1, fmt/clippy/test, commit + tag + push.

## Risks and Mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| wgpu "Invalid surface" on this X session (seen once with egui run) | UI won't boot | Task 1 boots a minimal window first; retry / fallback tiny-skia renderer if needed |
| Iced 0.14 API drift vs docs (master vs release) | Compile churn | Compiler-driven iteration; pin 0.14.0 |
| Modal/dialog ergonomics in retained mode | UX friction | Use official modal example pattern |

## Open Questions

- None — library choice (Iced) is the standard pure-Rust native option; licensing MIT/Apache fits the repo.