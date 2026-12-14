# Truss Launcher

> [!IMPORTANT]
> **AI disclosure:** Truss Launcher is written with an AI model (Anthropic's Claude, through
> Claude Code). All features are tested before release.

[![Codacy grade](https://app.codacy.com/project/badge/Grade/0f0db3cc3bf14d568b1a0383139326ce)](https://app.codacy.com/gh/graindead/truss-launcher/dashboard)

Truss Launcher is a launcher for [Clone Hero](https://clonehero.net). It finds your installs,
starts the game signed in to your account, downloads any version, and updates installs in place
with a way back. It's a companion to [Truss](https://github.com/graindead/truss), and it's
unofficial: it isn't made by or affiliated with the Clone Hero developers.

It's a single .exe (about 15 MB, Windows). There's no installer:
[download it](https://github.com/graindead/truss-launcher/releases/latest) and run it.

## Features

**Your installs.** Truss Launcher lists the installs the official launcher knows about, the usual
`Documents\Clone Hero` folder and any folder you add. Each shows its version, release channel,
whether it's portable, and how long you've played it. Give an install a name of your own (say
"Main" and "Tourneys") and its own launch options, and pick a default for the Play button at the
top.

**Accounts.** Sign in and Play starts Clone Hero signed in, so your scores go to the
leaderboards. Sign in to as many accounts as you like and pick which one plays from the account
menu in the title bar. Signing in happens on Clone Hero's own site
(leaderboards.clonehero.net), with Discord or Google, the same way as in the official launcher;
your password never passes through Truss Launcher. Sign-ins are kept encrypted for your Windows
user only.

**Download any version.** Every Windows build on Clone Hero's
[GitHub releases](https://github.com/clonehero-game/releases), stable and PTB, with their
release notes. Zip, 7z and rar releases all work, and downloads resume where they stopped. Each
one is checked against GitHub's SHA-256 before it's unpacked. Versions GitHub only has as an
installer are installed without an admin prompt: the installer runs hidden, every file is checked
against Clone Hero's official file list, and nothing it sets up (shortcuts, uninstall entries) is
left behind. Each version goes into a new folder you pick, as a portable install (the default) or
a normal one.

**Portable or normal.** A portable install keeps its settings, scores and songs folder inside its
own folder, shared with nothing; normal installs share theirs. Clone Hero runs portable when a
`GameData` or `PlayerData` folder is next to its exe. A normal install can be made portable with
one click.

**Updates you can undo.** When a newer version is out, your default install offers it (dismiss
it if you're staying put). Truss Launcher downloads it and shows you exactly what would change
(files replaced, added and already the same) before anything does. Updating unpacks the new files
beside the install first, then swaps them in. If any step fails, everything is put back. The
replaced files are kept, so you can go back to the old version. An update only ever writes the
game's own files: your songs, settings and PlayerData are never part of it.

**Songs folders and settings.** Each install's page lists the songs folders it scans: add one,
open one, or untick it to leave it out without losing it. Copy settings brings another install's
settings, profiles and custom content over, keeping this install's own songs folders unless you
ask, and the last copy can be undone.

**FST.** Install [Faster Scanning Thing](https://github.com/graindead/faster-scanning-thing) on an
install with one click: the release for that install's version, checked against GitHub's
SHA-256. Update it, turn it off without deleting it, or remove it. A `winhttp.dll` that isn't FST
is never touched.

**Clone Hero 1.0.0.4080 without rescans.** 4080 can't read a 1.1 song cache, so switching
between them meant a full rescan. Convert song cache on a 4080 install's page (or turn it on in
Settings to happen before Play) makes 4080's cache from your default install's: same songs, same
checksums, nothing rescanned. Installs other than the default also get a song cache file of their
own, so they don't overwrite the default's.

**News.** Clone Hero's news in its own tab, from the same feed the official launcher reads
(`clonehero.net/json/news-full.json`). It's loaded when you first
open the tab and again only when you press Reload. Pictures and videos open on clonehero.net.

**Gallery.** Your Clone Hero screenshots from every install in one grid, newest first, with a
song search. Click one to see it big; right-click to copy it, ready to paste into Discord.
Thumbnails are cached, and the screenshots themselves are only read.

**Check and copy.** Check an install's files against the official file list for its version,
or copy a version's game files into a folder of their own.

**Themes.** All of Truss's themes, and the ones you've made in Truss. The window, its icon,
taskbar pins and shortcuts take the theme's colours.

## Performance

Truss Launcher is a native Rust app drawn on the graphics card with [iced](https://iced.rs), not
a web page in an Electron wrapper. There's no bundled browser, so it opens instantly and runs
light.

- Finding your installs reads a few small files; it doesn't scan your drives.
- Checking files, downloading and unpacking run in the background, so the window never stalls.
- Files are checked with BLAKE3, one of the fastest hashes there is.
- Downloaded archives are deleted once they're unpacked, so nothing piles up.

## What it touches

- The official launcher's files (`%APPDATA%\net.clonehero`) are only read, never written.
- Truss Launcher's settings: `%APPDATA%\Truss Launcher\data\launcher.json`. The sign-ins,
  encrypted with Windows DPAPI: `accounts.dat` in the same folder.
- Screenshot thumbnails: `%LOCALAPPDATA%\Truss Launcher\cache\thumbnails`.
- Downloads in progress: `%LOCALAPPDATA%\Truss Launcher\cache`, deleted once installed.
- Inside an install it updates: a `.truss-launcher` folder for staging files and the backups.
- In an install's settings folder (`PlayerData`, or `Documents\Clone Hero` for normal installs):
  `settings.ini` and `profiles.ini` when you change songs folders or copy settings, and a
  `.truss-launcher` folder with the last copy's backup and the songs folders you've turned off.
- Clone Hero's data folder (`%USERPROFILE%\AppData\LocalLow\srylain Inc_\Clone Hero`): a 4080
  install's song cache when you convert it, with the old one kept as `.bak`; and `cache_file` in an
  install's settings.ini when it needs a song cache file of its own.
- Next to `Clone Hero.exe`, only when you ask: FST's `winhttp.dll` (or `winhttp.dll.off` while
  it's turned off).
- "Remove from list" only hides an install; nothing is deleted.

## Open source

Truss Launcher is fully open source under GPL-3.0, like Truss, and it always will be. All of its
code is here, and anyone can read it, build it or change it.

Clone Hero belongs to its developers. Truss Launcher downloads builds only from Clone Hero's own
GitHub releases and signs in only through Clone Hero's own site; it doesn't host or change the
game. If you're one of the developers and want something changed or taken out, open an issue or
get in touch and it will be.

## Credits and licence

- [Clone Hero](https://clonehero.net), by its developers: the game, its GitHub releases, its
  official file lists and its sign-in.
- [Truss](https://github.com/graindead/truss): the themes, the title bar and the icon's style.
- [Faster Scanning Thing](https://github.com/graindead/faster-scanning-thing): the FST mod installed
  from an install's page.
- Built with iced, tokio, reqwest, rustls, serde, BLAKE3, RustCrypto, zip, sevenz-rust2, unrar
  (RARLAB's UnRAR), zstd, image, rfd and windows-rs, among others; Settings > Credits links them all.

Truss Launcher is licensed GPL-3.0 (see `LICENSE`).

---

## For developers

### Building

```
cargo build --release
```

That gives you `target/release/truss-launcher.exe`, about 15 MB. The C runtime is linked in, so
it runs on a fresh Windows install. It needs a recent Rust (edition 2024).

### Tests

```
cargo test --release
```

Some tests use the network or your own installs, and are off unless you ask for them:

- Find this PC's installs and check their files: `cargo test --release -- --ignored --nocapture this_pc`
- Download a small file from Clone Hero's GitHub (resumed partway), check it and unpack it:
  `cargo test --release -- --ignored --nocapture live_download`
- Install an old 7z or rar release: `cargo test --release -- --ignored --nocapture live_7z` (or `live_rar`)
- Run a version's installer hidden and check what it leaves:
  `cargo test --release -- --ignored --nocapture live_installer`
- Check this repo's latest release: `cargo test --release -- --ignored --nocapture live_check`

### Releases and updates

Truss Launcher checks this repo's latest GitHub release when it starts (Settings > Truss
Launcher). It can download the new version, check its SHA-256 and restart into it.

To publish a release, set `version` in `Cargo.toml`, add a section for it to `CHANGELOG.md`,
commit, then push a matching tag:

```
git tag v0.2.0
git push origin main v0.2.0
```

GitHub Actions (`.github/workflows/release.yml`) runs the tests, builds `truss-launcher.exe` and
publishes it with `truss-launcher.exe.sha256`, using the CHANGELOG section as the release notes.

### Where things are

- `src/main.rs`: the iced UI (installs, Download and Settings pages, account menu)
- `src/installs.rs`: finding installs, and what Truss Launcher keeps about them
- `src/account.rs`: Clone Hero sign-in and the saved accounts (DPAPI)
- `src/releases.rs`: the version list (GitHub releases and Clone Hero's own list), downloads and
  unpacking .zip, .7z and .rar
- `src/installer.rs`: running a version's installer hidden, without admin, and cleaning up after it
- `src/official.rs`: Clone Hero's official file lists, checked with BLAKE3
- `src/update.rs`: in-place updates, their backups and undo
- `src/files.rs`: checking an install's files and copying a version aside
- `src/self_update.rs`: updating Truss Launcher itself
- `src/themes.rs`, `src/truss_themes.rs`, `src/style.rs`: themes (Truss's, and the ones made in Truss)
- `src/title_bar.rs`, `src/window_frame.rs`: the title bar and rounded window corners
- `src/icon_paint.rs`, `src/taskbar_icon.rs`, `build.rs`: the icon in each theme's colours
