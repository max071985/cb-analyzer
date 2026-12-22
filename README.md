# CB Analyzer

A Windows app that finds faults on circuit boards by comparing thermal captures. You photograph a powered board with a **FLIR C5** thermal camera, and the app compares it with a known-good reference board and marks the parts that run too hot (shorts, overloaded chips) or too cold (dead rails, open fuses).

It works offline, keeps all data on your PC, and is available in English and Russian.

![An inspection with hot spots marked on the board](docs/screenshots/en/04-inspect-hot.png)

## Install

Download the latest version from [Releases](https://github.com/max071985/cb-analyzer/releases/latest):

| File | Use it for |
|---|---|
| `…-setup.exe` | Normal installation for one user |
| `…-portable.zip` | Running from a folder, with the data kept beside the program |
| `….msi` | Installation for all users of a PC |

The files are not code-signed, so Windows may show a SmartScreen warning. From 0.4.1 on, the app updates itself from **Settings → Updates** and keeps your data.

## Use

1. **Add a board** and load a FLIR capture of a known-good one as the reference, for the front, the back or both.
2. **Capture the board under test** at the same angle and distance, after the same warm-up time.
3. **Drop the capture into the app.** It aligns the two images and lists the hot and cold suspects.

Use the original `.jpg` files from the camera. Screenshots and edited copies lose the temperature data.

## Documentation

- **User manual:** [English](docs/user-manual.md) · [Русский](docs/user-manual.ru.md) (also in the app under **Settings → Open user manual**)
- [Architecture](docs/architecture.md): how alignment, analysis and storage work
- [Themes](docs/themes.md): making your own `.cbtheme`

## Development

You need Windows, a recent stable [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```sh
cd apps/desktop
npm install
npm run tauri:dev      # run the app
npm run tauri:build    # build the installers
npm test               # interface tests
cargo test --workspace # Rust tests
```

| Folder | Contents |
|---|---|
| `apps/desktop` | Desktop app (Tauri, React, TypeScript) |
| `crates/cb-core` | Reading captures, alignment and analysis |
| `crates/cb-store` | Boards, references and history (SQLite) |
| `crates/cb-camera` | Import from a camera connected by USB |
| `crates/cb-cli` | Command-line tool (`cargo run -p cb-cli -- --help`) |
| `raw-data` | Sample FLIR C5 captures |
