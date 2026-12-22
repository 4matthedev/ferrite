# Premium Client UI — v0.5.0-beta.2

## Goal
Turn the current single-screen launcher into a premium multi-screen Minecraft client UI per the
user's visual direction: charcoal layers, subtle borders, restrained accents, hover/press states,
sparing rounded corners, crisp type hierarchy, consistent spacing. Every interactive element real.

## Screens (left nav sidebar)
1. **Play** — hero artwork card for selected profile/version, PLAY button (primary),
   phase-based progress indicator (manifest → version files → assets → Java → launching),
   status line.
2. **Instances** — profile cards (name, version, auth type, RAM) with select/new/rename/clone/delete.
3. **Mods** — list `.zip`/`.jar` files in selected profile's `mods/` dir; add via path input;
   remove file; "Open mods folder". (No loader yet — that stays a later milestone; listing/removing
   files is real functionality today.)
4. **Settings** — selected profile: RAM slider, java path, JVM args (persisted immediately).
5. **Account** — selected profile auth: username, auth type, MS token expiry, sign-out (switch to
   offline re-auth via create flow), device-code sign-in modal entry point.

## Design system (in-code constants)
- Colors: bg layers (base/raised/overlay), border low-alpha white, text primary/secondary, one accent (violet).
- Spacing: 4/8/12/16/24 scale. Radii: 8px cards, 6px controls, used sparingly.
- Buttons: custom style closures with Hovered/Pressed/Disabled states from palette.
- Typography: screen title 24/600, section 14/600 secondary-caps, body 14, meta 12.

## Keyboard
`iced::keyboard::listen()` subscription: Enter = launch (Play screen), Ctrl+N = new instance,
Ctrl+1..5 = switch screens, Esc = close dialog/modal.

## Progress indicator
Shared `Arc<Mutex<Progress { phase, phases, detail }>>`; run_launch updates phase at each step
(5 phases). Play screen shows a segmented progress bar + detail text. No library surgery:
mojang fns already log counts; phases are deterministic.

## Constraints
- No new dependencies (file dialogs need rfd — skipped; path input instead).
- UI logic stays in main.rs (binary crate); library modules untouched except progress hooks in run_launch (binary-local).
- Responsive: Fill-based layout; sidebar fixed 240. Window-size-driven collapse skipped (needs resize events; noted as nit).

## Tasks
1. Nav + screen skeleton + design system (surfaces, borders, button styles, spacing constants)
2. Play screen: hero card + progress phases wired through run_launch
3. Instances screen: profile cards + CRUD dialogs
4. Mods screen: list/add/remove mods + open folder
5. Settings + Account screens
6. Keyboard shortcuts + Esc handling
7. Ship: fmt/clippy/test, ROADMAP, version 0.5.0-beta.2, commit+tag+push

## Risks
- Iced 0.14 style closures + theme plumbing churn (compile-driven).
- No per-version artwork (only hero); "large version artwork cards" interpreted as hero + instance cards.
- Mods without a loader are inert — screen is file management only until v0.6.