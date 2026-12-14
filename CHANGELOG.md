# Changelog

## Unreleased

- Copy settings from one install to another: settings.ini, profiles.ini and custom content. Each install keeps its own songs folders unless you choose otherwise. What's replaced is backed up, and the last copy can be undone.
- New icon: a truss L with a play badge, so it's told apart from Truss.
- Songs folders on each install's page: add, open, remove, and untick a folder to leave it out without losing it.
- Mods: install, update, turn off or remove FST (Faster Scanning Thing), the right release for the install's version, checked against GitHub's checksum. A `winhttp.dll` that isn't FST is left alone.
- Messages at the bottom fade out after a few seconds, in a thin footer that keeps its size, and Copy settings says "Copied ✓" for a moment after a copy.

## v0.1.0

The first release.

- Finds your Clone Hero installs (including the official launcher's) and lists them with their version, channel and whether they're portable.
- Play any install, with its own launch options. Playtime and last played are tracked per install.
- Sign in to Clone Hero, so the game starts with your account online. Several accounts can be signed in; pick which one plays from the account menu. Sign-ins are kept encrypted for your Windows user only.
- Rename installs, e.g. "Main" and "Tourneys"; the version stays in sight under the name.
- Download any version from Clone Hero's GitHub releases, as a portable or normal install, checked against GitHub's checksum. Stable and PTB versions are listed separately, and zip, 7z and rar releases all work.
- Install 1.0.0.4080 and 1.0.0.4080-patch (the Unity security patched build used for tournaments) without an admin prompt: GitHub's installer is run hidden, every file is checked against Clone Hero's official file list, and nothing it sets up is left behind.
- Update an install in place to the newest version. What's replaced is backed up, and an update can be undone. The update prompt only shows on your default install, and can be dismissed.
- Make a normal install portable.
- Check an install's game files against the official manifests, and copy a version to keep it aside.
- Truss Launcher updates itself from its own GitHub releases.
- Settings with all of Truss's themes; the window, taskbar pins and shortcuts take the theme's colours.
- Truss's own title bar with page tabs, and rounded window corners on Windows 11.
