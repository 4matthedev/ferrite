# Ferrite

> ⚠️ Logo placeholder — replace with the Ferrite mark.

**Ferrite** is a native, blazing-fast Minecraft launcher/client written in Rust.
Its core feature is **fully isolated profiles**: every profile gets its own game
directory, saves, mods, config, and Java runtime. Zero shared state, and Ferrite
never touches your real `.minecraft` folder.

![screenshot placeholder](docs/screenshot.png)

## Features

- **Profile isolation** — each profile is a self-contained directory under your
  app data dir (`minecraft/`, `saves/`, `mods/`, `config/`, `runtime/`, `profile.json`).
- **Version management** — downloads vanilla versions from Mojang's piston-meta
  API with SHA1 verification, extracts LWJGL natives, fetches asset indexes.
- **Dual authentication** — Microsoft account (OAuth 2.0 device code flow with
  full Xbox Live → XSTS → Minecraft token chain, silent refresh) or offline mode.
- **Java runtime auto-management** — picks the right Java major version per
  Minecraft version (8 / 17 / 21) and downloads it from Adoptium into the profile.
- **Mod loaders** — Fabric and NeoForge support, plus a mod manager for `.zip` mods.
- **Native UI** — Iced (wgpu-rendered), MISTY-inspired dark indigo theme with Minecraft key art hero, no webviews. Single binary.

## Build

Requires a stable Rust toolchain (edition 2021+).

```sh
git clone https://github.com/4matthedev/ferrite
cd ferrite
cargo build --release
# binary: target/release/ferrite
```

On Linux you need a C toolchain + cmake (pulled in transitively by the TLS stack).

## Microsoft account setup (device code flow)

Ferrite does not ship a Microsoft client ID. To sign in with your Microsoft
account you must register a free Azure AD application:

1. Go to [Azure Portal → App registrations](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) and create a new registration.
2. Under **Authentication**, enable **Allow public client flows** (device code flow).
3. Copy the **Application (client) ID** into Ferrite's settings, or set the
   environment variable `FERRITE_MS_CLIENT_ID`.

## Offline mode

Offline mode exists **solely** for LAN play and servers with `online-mode=false`.
The UUID is derived exactly the way vanilla Minecraft derives it, so worlds and
servers see a consistent identity.

## Legal

- **You must own Minecraft.** Ferrite is a launcher, not a game distribution.
  It downloads game files only from Mojang's official endpoints and never
  implements any auth-bypass, session-stealing, or piracy features.
- **Microsoft mode** uses the official OAuth 2.0 device code flow and Mojang's
  public authentication APIs. Your tokens are stored per-profile with
  restrictive file permissions and are never uploaded anywhere.
- **Offline mode** is a vanilla-supported feature for `online-mode=false`
  servers and LAN. It does not bypass authentication for online servers.
- Minecraft is a trademark of Mojang Synergies AB. Ferrite is not affiliated
  with or endorsed by Mojang or Microsoft.

## License

MIT — see [LICENSE](LICENSE).