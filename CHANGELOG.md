# Changelog

## v0.7.2

- FST 2.1.0 and later are offered again: 2.0.0 was the newest that showed.
- FST's version shows even when it was installed outside Truss Launcher or isn't a release's own file.
- An FST older than the one installed is never offered.

## v0.7.1

- Removing FST also clears out the `FST` folder that the next FST version keeps its files in. The play history stays.

## v0.7.0

- Play becomes Close while the game runs, and closes it the way its own X button does.
- Games that are already running are noticed, even when they were started outside Truss Launcher: they show as running, can be closed from here, and their files can't be replaced meanwhile.
- Restarting Truss Launcher during a game no longer loses that game's playtime.
- Versions before 1.1, such as 4080, start without the sign-in, and no longer show an error about your account.

## v0.6.0

- The window reopens where you left it: its size, place, maximized state and tab.
- Converting a song cache for 4080 is much faster: only songs that changed since the last conversion have their song.ini read, and those on several threads.
- Less explanation text on the pages.
- The Installs and News lists: the scrollbar no longer covers the selected row's edge, and the list's border isn't cut off at the bottom.

## v0.5.0

- Gallery tab: every install's Clone Hero screenshots, newest first, with cached thumbnails and a song search. Click one to enlarge it (arrow keys step through, Esc goes back); right-click, or Copy, puts it on the clipboard to paste into Discord, a chat or an image editor.
- Settings: Convert song cache before playing is a toggle switch.

## v0.4.0

- News tab: Clone Hero's news, from the same feed as the official launcher. Posts with their headings, lists and links; Open on clonehero.net for pictures and videos. Loaded when the tab first opens, and on Reload.
- Credits in Settings: Clone Hero, FST, Truss and the libraries Truss Launcher is built with, each linked.
- No empty gap on install pages that have no Song cache section.

## v0.3.1

- Check for updates on Settings answers right next to the button (checking, up to date, update, download progress, restart), and the banner at the top isn't shown on Settings.

## v0.3.0

- Convert song cache: a 4080 install can use your default 1.1 install's song cache, so Clone Hero 1.0.0.4080 doesn't rescan your songs. A button on 4080 install pages, with a progress bar, or automatic before Play (Settings > Clone Hero 1.0.0.4080, which hides the button). The old cache is kept as a .bak.
- Installs other than the default get a song cache file of their own (songcache1.bin, songcache2.bin...) when they'd share the default's, so they don't overwrite it. New portable installs get one before their first start.

## v0.2.0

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
