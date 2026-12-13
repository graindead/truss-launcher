# Truss Launcher

> [!IMPORTANT]
> **AI disclosure:** Truss Launcher is written with an AI model (Anthropic's Claude, through
> Claude Code). All features are tested before release.

Truss Launcher is a launcher for [Clone Hero](https://clonehero.net). It finds your installs,
starts the game (signed in, if you like), downloads any version, and updates installs in place
with a way back. It's a companion to [Truss](https://github.com/graindead/truss), and it's
unofficial: it isn't made by or affiliated with the Clone Hero developers.

It's a single .exe (about 10 MB, Windows). There's no installer: build it and run it.

## Features

**Your installs.** Truss Launcher lists the installs the official launcher knows about, the usual
`Documents\Clone Hero` folder and any folder you add. Each shows its version, release channel,
whether it's portable, and how long you've played it. Give an install its own launch options,
and pick a default for the Play button at the top.

**Sign in.** Sign in once and Play starts Clone Hero signed in to your account, so your scores
go to the leaderboards. Signing in happens on Clone Hero's own site (leaderboards.clonehero.net),
with Discord or Google, the same way as in the official launcher; your password never passes
through Truss Launcher. The sign-in is kept encrypted for your Windows user only.

**Download any version.** The Windows builds on Clone Hero's
[GitHub releases](https://github.com/clonehero-game/releases), stable and PTB, with their
release notes (the oldest few are installers or 7z archives, so they aren't listed). Downloads resume where they stopped, and each one is checked against GitHub's SHA-256
before it's unpacked. Each version goes into a new folder you pick, as a portable install (the
default) or a normal one. A new version can reach the official launcher before GitHub; Truss
Launcher says when that's the case.

**Portable or normal.** A portable install keeps its settings, scores and songs folder inside its
own folder, shared with nothing; normal installs share theirs. Clone Hero runs portable when a
`GameData` or `PlayerData` folder is next to its exe. A normal install can be made portable with
one click.

**Updates you can undo.** When a newer version is out, Truss Launcher downloads it and shows you
exactly what would change (files replaced, added and already the same) before anything does.
Updating unpacks the new files beside the install first, then swaps them in. If any step fails,
everything is put back. The replaced files are kept, so you can go back to the old version. An
update only ever writes the game's own files: your songs, settings and PlayerData are never
part of it.

**Check and copy.** Check an install's files against the official file list for its version,
or copy a version's game files into a folder of their own.

## What it touches

- The official launcher's files (`%APPDATA%\net.clonehero`) are only read, never written.
- Truss Launcher's settings: `%APPDATA%\Truss Launcher\data\launcher.json`. The sign-in, encrypted
  with Windows DPAPI: `session.dat` in the same folder.
- Downloads in progress: `%LOCALAPPDATA%\Truss Launcher\cache\downloads`, deleted once installed.
- Inside an install it updates: a `.truss-launcher` folder for staging files and the backups.
- "Remove from list" only hides an install; nothing is deleted.

## Open source

Truss Launcher is fully open source under GPL-3.0, like Truss. All of its code is here, and
anyone can read it, build it or change it.

Clone Hero belongs to its developers. Truss Launcher downloads builds only from Clone Hero's own
GitHub releases and signs in only through Clone Hero's own site; it doesn't host or change the
game. If you're one of the developers and want something changed or taken out, open an issue or
get in touch and it will be.

---

## For developers

### Building

```
cargo build --release
```

That gives you `target/release/truss-launcher.exe`, about 10 MB. The C runtime is linked in, so
it runs on a fresh Windows install. It needs a recent Rust (edition 2024).

### Tests

```
cargo test --release
```

Some tests use the network or your own installs, and are off unless you ask for them:

- Find this PC's installs and check their files: `cargo test --release -- --ignored --nocapture this_pc`
- Download a small file from Clone Hero's GitHub (resumed partway), check it and unpack it:
  `cargo test --release -- --ignored --nocapture live_download`
