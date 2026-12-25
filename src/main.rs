#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Truss Launcher: a fast launcher for Clone Hero installs.

mod account;
mod clipboard;
mod files;
mod gallery;
mod game_window;
mod official;
mod icon_paint;
mod installer;
mod installs;
mod mods;
mod news;
mod releases;
mod self_update;
mod settings_copy;
mod song_cache;
mod style;
mod taskbar_icon;
mod themes;
mod title_bar;
#[cfg(test)]
mod test_util;
mod truss_themes;
mod update;
mod window_frame;

use files::Event;
use iced::widget::{Column, button, column, container, progress_bar, row, scrollable, space, text, text_input};
use iced::{Alignment, Element, Font, Length, Task, Theme};
use account::Session;
use installs::{Install, Store};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const RENAME_ID: &str = "rename-install";

const BOLD: Font = Font { weight: iced::font::Weight::Bold, ..Font::DEFAULT };

const MIN_SIZE: iced::Size = iced::Size::new(760.0, 480.0);

pub fn main() -> iced::Result {
    let store = Store::load();
    let theme = theme_by_name(store.theme.as_deref(), &truss_themes::load());
    // Reopen where it was: the same size, and the same place if that's still on a screen.
    let place = store.window;
    let size = place.map_or(iced::Size::new(1000.0, 680.0), |p| iced::Size::new(p.width.max(MIN_SIZE.width), p.height.max(MIN_SIZE.height)));
    let position = match place {
        Some(p) if p.positioned && on_screen(p) => iced::window::Position::Specific(iced::Point::new(p.x, p.y)),
        _ => iced::window::Position::Centered,
    };
    iced::application(App::boot, App::update, App::view)
        .title("Truss Launcher")
        .theme(App::theme)
        .subscription(App::subscription)
        .exit_on_close_request(false)
        .window(iced::window::Settings {
            size,
            position,
            maximized: place.is_some_and(|p| p.maximized),
            min_size: Some(MIN_SIZE),
            exit_on_close_request: false,
            // Truss Launcher draws its own title bar (title_bar.rs), like Truss.
            decorations: false,
            icon: app_icon(&theme).or_else(|| iced::window::icon::from_file_data(icon_paint::BASE_PNG, None).ok()),
            ..Default::default()
        })
        .run()
}

/// Whether a saved window place is still (mostly) on the screens there are now: its title bar's
/// top-left 120 × 40 has to be inside them, so it can be grabbed and moved.
#[cfg(windows)]
fn on_screen(p: installs::WindowPlace) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    let (x, y, w, h) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
    let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
    w > 0.0 && p.x >= x - 8.0 && p.y >= y - 8.0 && p.x + 120.0 <= x + w && p.y + 40.0 <= y + h
}

#[cfg(not(windows))]
fn on_screen(_p: installs::WindowPlace) -> bool {
    true
}

/// Every theme: Truss's and iced's, then the ones made in Truss.
fn all_themes(made_in_truss: &[Theme]) -> Vec<Theme> {
    themes::all().into_iter().chain(made_in_truss.iter().cloned()).collect()
}

/// The saved theme, or the first (Rust) when it's unset or gone.
fn theme_by_name(name: Option<&str>, made_in_truss: &[Theme]) -> Theme {
    name.and_then(|n| all_themes(made_in_truss).into_iter().find(|t| t.to_string() == n)).unwrap_or_else(themes::rust_theme)
}

/// The app icon in a theme's colours (see icon_paint.rs).
fn app_icon_rgba(theme: &Theme) -> Option<(Vec<u8>, u32, u32)> {
    let (accent, bg) = themes::icon_colors(theme);
    icon_paint::recolor(accent, bg)
}

fn app_icon(theme: &Theme) -> Option<iced::window::Icon> {
    let (rgba, w, h) = app_icon_rgba(theme)?;
    iced::window::icon::from_rgba(rgba, w, h).ok()
}

/// Points this exe's taskbar pins and shortcuts at the theme's icon embedded in the exe (see
/// build.rs), or back at the main icon for the first (Rust) theme and themes made in Truss.
fn pin_icon_task(theme: &Theme) -> Task<Message> {
    let name = theme.to_string();
    let i = themes::all().iter().position(|t| t.to_string() == name).unwrap_or(0);
    let id = (i > 0).then(|| themes::ICON_ID_BASE + i as u16);
    Task::perform(async move { tokio::task::spawn_blocking(move || taskbar_icon::apply(id)).await }, |_| Message::Nothing)
}

/// Rounds the window's corners and drops its border line (Windows 11), in the theme's colours.
/// Applied again shortly after, in case the window wasn't fully set up the first time.
fn frame_task(theme: &Theme) -> Task<Message> {
    let p = theme.palette();
    let rgb = |c: iced::Color| [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
    let (bg, text) = (rgb(p.background), rgb(p.text));
    let at = move |delay_ms: u64| {
        Task::perform(tokio::time::sleep(std::time::Duration::from_millis(delay_ms)), |_| ())
            .then(|_| iced::window::oldest())
            .and_then(iced::window::raw_id::<Message>)
            .map(move |hwnd| {
                window_frame::apply(hwnd, bg, text);
                Message::Nothing
            })
    };
    Task::batch([at(0), at(500)])
}

/// What the main area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Install,
    Versions,
    News,
    Gallery,
    Settings,
}

/// Work on one install's files.
#[derive(Debug, Clone)]
enum Job {
    Checking(usize, usize),
    Checked(Arc<files::Report>),
    Copying(usize, usize),
    Copied(PathBuf),
    Failed { copy: bool, message: String },
}

impl Job {
    fn busy(&self) -> bool {
        matches!(self, Job::Checking(..) | Job::Copying(..))
    }
}

#[derive(Clone, PartialEq)]
enum Status {
    Info(String),
    Error(String),
}

/// How long the status line stays before it fades, and how long the fade takes. Errors stay longer.
const STATUS_HOLD: Duration = Duration::from_secs(4);
const ERROR_HOLD: Duration = Duration::from_secs(10);
const STATUS_FADE: Duration = Duration::from_millis(1500);
/// How long the game gets to close before the button can be pressed again.
const CLOSE_WAIT: Duration = Duration::from_secs(10);
/// Screenshots the Gallery grid shows at a time.
const GALLERY_PAGE: usize = 48;
/// How long the Copy settings button says Copied.
const COPIED_FOR: Duration = Duration::from_secs(3);
/// One line of 12 px text.
const STATUS_LINE: f32 = 16.0;

impl Status {
    fn hold(&self) -> Duration {
        match self {
            Status::Info(_) => STATUS_HOLD,
            Status::Error(_) => ERROR_HOLD,
        }
    }
}

/// Signing in to Clone Hero.
enum SignIn {
    Idle,
    Starting,
    /// The browser has the sign-in page; `shape` is the latest status reply's form.
    Waiting { url: String, shape: String },
}

struct App {
    theme: Theme,
    store: Store,
    installs: Vec<Install>,
    selected: Option<String>,
    /// The install whose game is running (one at a time).
    running: Option<String>,
    /// The running game's process id (0 when there's none).
    game_pid: Arc<AtomicU32>,
    /// Every Clone Hero running, whoever started it, and the installs (by key) they belong to.
    games: Vec<game_window::Game>,
    open: HashMap<String, u32>,
    /// The game (process id) that's been asked to close.
    closing: Option<u32>,
    jobs: HashMap<String, Job>,
    status: Option<Status>,
    /// When the status line last changed, for fading it out.
    status_since: Option<Instant>,
    /// The Clone Hero sign-in, given to the game on Play.
    /// Every signed-in Clone Hero account; the active one is given to the game on Play.
    accounts: account::Accounts,
    /// The account button's menu is open.
    account_menu: bool,
    /// The Manage Accounts window is open.
    manage_accounts: bool,
    sign_in: SignIn,
    sign_in_task: Option<iced::task::Handle>,
    /// Versions to download (`None` while loading).
    catalog: Option<Result<releases::Catalog, String>>,
    page: Page,
    /// Themes made in Truss, read at start-up.
    truss_themes: Vec<Theme>,
    /// The window icon in the current theme's colours, for the Settings preview.
    icon_preview: Option<iced::widget::image::Handle>,
    title_bar: title_bar::TitleBar,
    /// The Download tab lists PTB versions rather than stable ones.
    show_ptb: bool,
    /// The release whose notes are open, by tag.
    notes_open: Option<String>,
    /// Installs in progress or finished, by release tag.
    downloads: HashMap<String, Download>,
    /// In-place updates being checked, waiting for a yes, or applied, by install key.
    updates: HashMap<String, Download>,
    self_update: SelfUpdate,
    /// An install being renamed (by key) and the name typed so far.
    renaming: Option<(String, String)>,
    /// Copy settings: the install picked to copy from, by target install key.
    copy_from: HashMap<String, String>,
    /// Copy settings: the songs folders come along too.
    copy_songs: bool,
    /// When settings were last copied into an install (by key), so its button says Copied for a moment.
    copied_at: HashMap<String, Instant>,
    /// Screenshots from every install, newest first (`None` until the Gallery tab is opened).
    gallery: Option<Vec<gallery::Shot>>,
    gallery_info: HashMap<PathBuf, Result<gallery::Info, String>>,
    /// How many screenshots the grid shows (more on Show more).
    gallery_shown: usize,
    gallery_open: Option<usize>,
    /// Gallery search: text in the song name.
    gallery_search: String,
    gallery_job: Option<iced::task::Handle>,
    /// The window's size and place when not maximized, saved when it closes.
    place: installs::WindowPlace,
    /// A size or place just seen, kept once it's clear the window isn't maximized.
    pending_size: Option<iced::Size>,
    pending_pos: Option<iced::Point>,
    /// Clone Hero's news (`None` until the News tab is first opened, then while loading).
    news: Option<Result<Vec<news::Post>, String>>,
    news_loading: bool,
    news_selected: usize,
    /// Song caches being made, by install key: songs done of how many.
    cache_jobs: HashMap<String, (usize, usize)>,
    /// FST's releases (`None` while loading).
    mods: Option<Result<mods::Catalog, String>>,
    /// FST downloads in progress, by install key.
    mod_jobs: HashMap<String, Download>,
}

/// An install in the Copy settings list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pick {
    key: String,
    label: String,
}

impl std::fmt::Display for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// Updating Truss Launcher itself.
enum SelfUpdate {
    Idle,
    Checking { manual: bool },
    UpToDate,
    Available(self_update::Release),
    Installing(self_update::Release, f32),
    /// Installed; restarting runs this version.
    Ready(String),
    Failed(String),
}

struct Download {
    state: releases::Event,
    handle: Option<iced::task::Handle>,
}

#[derive(Debug, Clone)]
enum Message {
    SignIn,
    SignInEvent(account::Event),
    CancelSignIn,
    OpenSignInLink,
    /// Signs out of one account (by `Session::key`).
    SignOut(String),
    /// Plays as this account (by key), or without one.
    UseAccount(Option<String>),
    ToggleAccountMenu,
    ManageAccounts,
    /// Closes the account menu and the Manage Accounts window.
    CloseOverlays,
    SignOutAll,
    AccountChecked(String, Result<account::Account, account::Problem>),
    /// Whether the game loaded the account after Play (`None`: couldn't tell).
    GameSignedIn(Option<bool>),
    Nothing,
    ShowInstalls,
    ShowVersions,
    ShowSettings,
    /// The Download tab: PTB versions (true) or stable ones.
    ShowPtb(bool),
    TitleBar(title_bar::Msg),
    WindowResized(iced::Size),
    WindowMoved(iced::Point),
    /// The window's close button, Alt+F4 or the taskbar: saves where the window is, then closes.
    CloseRequested(iced::window::Id),
    ThemePicked(String),
    LoadCatalog,
    CatalogLoaded(Result<releases::Catalog, String>),
    ToggleNotes(String),
    InstallVersion(String),
    InstallInto(String, Option<PathBuf>),
    Installing(String, releases::Event),
    CancelInstall(String),
    /// Check what updating an install (by key) to the newest version would change.
    UpdateCheck(String),
    Updating(String, releases::Event),
    ConfirmUpdate(String),
    CancelUpdate(String),
    RestoreBackup(PathBuf),
    DeleteBackup(PathBuf),
    BackupDone(Result<String, String>),
    /// New installs: normal (true) or portable (false).
    SetInstallNormal(bool),
    MakePortable(String),
    Refresh,
    Select(String),
    Play(String),
    Exited(String, Result<u64, String>),
    /// The running games changed.
    GamesOpen(Vec<game_window::Game>),
    /// Asks an install's running game to close, as its X button would.
    CloseGame(String),
    /// Some time after asking game `pid` to close.
    CloseWaited(u32),
    Args(String),
    MakeDefault(String),
    /// Copy settings into an install (target key) from another (source key).
    CopyFrom(String, String),
    CopySongs(bool),
    CopySettings(String),
    SettingsCopied(String, Result<String, String>),
    UndoSettingsCopy(String),
    AddSongsFolder(String),
    SongsFolderPicked(String, Option<PathBuf>),
    RemoveSongsFolder(String, usize),
    ToggleSongsFolder(String, usize, bool),
    LoadMods,
    /// Redraws the status line while it fades.
    StatusTick,
    ModsLoaded(Result<mods::Catalog, String>),
    ModInstall(String),
    ModEvent(String, releases::Event),
    ModOn(String, bool),
    ModRemove(String),
    ModPage,
    ShowNews,
    ShowGallery,
    RefreshGallery,
    GalleryReady(PathBuf, Result<gallery::Info, String>),
    GalleryMore,
    /// Enlarges a screenshot (by its place in the list).
    OpenShot(usize),
    CloseShot,
    /// The previous (-1) or next (+1) screenshot while one is enlarged.
    ShotStep(i32),
    GallerySearch(String),
    /// Copies a screenshot to the clipboard (right-click, or Copy).
    CopyShot(PathBuf),
    ShotCopied(Result<(), String>),
    OpenShotFile(PathBuf),
    ShowShotInFolder(PathBuf),
    LoadNews,
    NewsLoaded(Result<Vec<news::Post>, String>),
    /// A post on the News tab, by its place in the list.
    SelectNews(usize),
    /// A link in a news post (always an https or http page).
    OpenNewsLink(String),
    /// A page from Settings > Credits (only the links written there).
    OpenCredit(&'static str),
    /// Makes a 4080 install's song cache from the default install's (by key).
    ConvertSongCache(String),
    /// A song cache being made for an install (by key); `true` when Play waits for it.
    SongCache(String, bool, CacheEvent),
    SetAutoSongCache(bool),
    StartRename(String),
    RenameInput(String),
    SaveRename,
    CancelRename,
    /// Hides an install's update prompt until a version newer than this one is out.
    DismissUpdate(String, String),
    AddInstall,
    Added(Option<PathBuf>),
    Remove(String),
    OpenFolder(PathBuf),
    Check(String),
    CopyTo(String),
    CopyInto(String, Option<PathBuf>),
    Job(String, Event),
    CheckSelfUpdate,
    SelfUpdateChecked(Result<Option<self_update::Release>, String>),
    InstallSelfUpdate,
    SelfUpdateEvent(self_update::Event),
    RestartForUpdate,
    DismissSelfUpdate,
    OpenReleasePage(String),
}

impl App {
    fn boot() -> (App, Task<Message>) {
        let mut app = App {
            theme: themes::rust_theme(),
            store: Store::load(),
            installs: Vec::new(),
            selected: None,
            running: None,
            game_pid: Arc::default(),
            games: Vec::new(),
            open: HashMap::new(),
            closing: None,
            jobs: HashMap::new(),
            status: None,
            status_since: None,
            accounts: account::Accounts::load(),
            account_menu: false,
            manage_accounts: false,
            sign_in: SignIn::Idle,
            sign_in_task: None,
            catalog: None,
            page: Page::Install,
            truss_themes: truss_themes::load(),
            icon_preview: None,
            title_bar: title_bar::TitleBar::new(None),
            notes_open: None,
            show_ptb: false,
            downloads: HashMap::new(),
            updates: HashMap::new(),
            self_update: SelfUpdate::Checking { manual: false },
            renaming: None,
            copy_from: HashMap::new(),
            copy_songs: false,
            copied_at: HashMap::new(),
            cache_jobs: HashMap::new(),
            place: installs::WindowPlace { width: 1000.0, height: 680.0, ..Default::default() },
            pending_size: None,
            pending_pos: None,
            gallery: None,
            gallery_info: HashMap::new(),
            gallery_shown: GALLERY_PAGE,
            gallery_open: None,
            gallery_search: String::new(),
            gallery_job: None,
            news: None,
            news_loading: false,
            news_selected: 0,
            mods: None,
            mod_jobs: HashMap::new(),
        };
        self_update::cleanup_old();
        app.theme = theme_by_name(app.store.theme.as_deref(), &app.truss_themes);
        app.icon_preview = icon_handle(&app.theme);
        app.title_bar.set_icon(app_icon_rgba(&app.theme));
        app.reload();
        let expired: Vec<String> = app.accounts.list.iter().filter(|s| s.expired()).map(Session::key).collect();
        if !expired.is_empty() {
            let names: Vec<String> = expired.iter().filter_map(|k| app.accounts.remove(k)).map(|s| s.name()).collect();
            let _ = app.accounts.save();
            app.status = Some(Status::Info(format!("The sign-in for {} ran out. Sign in again to play online with it.", names.join(", "))));
        }
        // Make sure each saved sign-in still works (and pick up changed usernames).
        let check = Task::batch(app.accounts.list.iter().map(|s| {
            let key = s.key();
            Task::perform(account::me(s.session_token.clone()), move |r| Message::AccountChecked(key.clone(), r))
        }));
        let catalog = Task::perform(releases::catalog(), Message::CatalogLoaded);
        let me = Task::perform(self_update::check(), Message::SelfUpdateChecked);
        let mod_list = Task::perform(mods::catalog(), Message::ModsLoaded);
        let pins = pin_icon_task(&app.theme);
        let frame = frame_task(&app.theme);
        // Back to where it was: the window's last size and place, and the tab it was on.
        if let Some(p) = app.store.window {
            app.place = p;
        }
        let tab = match app.store.page.as_deref() {
            Some("download") => Task::done(Message::ShowVersions),
            Some("news") => Task::done(Message::ShowNews),
            Some("gallery") => Task::done(Message::ShowGallery),
            Some("settings") => Task::done(Message::ShowSettings),
            _ => Task::none(),
        };
        (app, Task::batch([check, catalog, me, mod_list, pins, frame, tab]))
    }

    fn theme(&self) -> Theme {
        self.theme.clone()
    }

    fn subscription(&self) -> iced::Subscription<Message> {
        let resized = iced::event::listen_with(|e, status, id| match e {
            iced::Event::Window(iced::window::Event::Resized(size)) => Some(Message::WindowResized(size)),
            iced::Event::Window(iced::window::Event::Moved(p)) => Some(Message::WindowMoved(p)),
            iced::Event::Window(iced::window::Event::CloseRequested) => Some(Message::CloseRequested(id)),
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(k), .. }) if status == iced::event::Status::Ignored => match k {
                iced::keyboard::key::Named::ArrowLeft => Some(Message::ShotStep(-1)),
                iced::keyboard::key::Named::ArrowRight => Some(Message::ShotStep(1)),
                iced::keyboard::key::Named::Escape => Some(Message::CloseShot),
                _ => None,
            },
            _ => None,
        });

        // Only while there's a status line: it's redrawn as it fades, then cleared.
        let fade = if self.status_since.is_some() || !self.copied_at.is_empty() {
            iced::time::every(Duration::from_millis(50)).map(|_| Message::StatusTick)
        } else {
            iced::Subscription::none()
        };
        let games = iced::Subscription::run(game_window::watch).map(Message::GamesOpen);
        iced::Subscription::batch([resized, fade, games])
    }

    /// The page tabs in the title bar.
    fn tabs(&self) -> Element<'_, Message> {
        let tab = |label: &'static str, page: Page, m: Message| -> Element<'_, Message> {
            container(style::tab(label, self.page == page, 13, m)).center_y(Length::Fill).padding([0, 6]).into()
        };
        row![
            tab("Installs", Page::Install, Message::ShowInstalls),
            tab("Download", Page::Versions, Message::ShowVersions),
            tab("News", Page::News, Message::ShowNews),
            tab("Gallery", Page::Gallery, Message::ShowGallery),
            tab("Settings", Page::Settings, Message::ShowSettings),
        ]
        .height(Length::Fill)
        .into()
    }

    fn reload(&mut self) {
        self.installs = installs::discover(&self.store);
        self.match_games();
        let listed = |k: &String| self.installs.iter().any(|i| &i.key == k);
        if !self.selected.as_ref().is_some_and(listed) {
            self.selected = self.store.default.clone().filter(listed).or_else(|| self.installs.first().map(|i| i.key.clone()));
        }
    }

    /// Works out which installs the running games belong to.
    fn match_games(&mut self) {
        let real = |p: &Path| installs::key(&p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
        self.open = self
            .games
            .iter()
            .filter_map(|g| {
                let exe = real(&g.exe);
                self.installs.iter().find(|i| real(&i.exe) == exe).map(|i| (i.key.clone(), g.pid))
            })
            .collect();
    }

    /// This install's game is running, or about to.
    fn is_running(&self, k: &str) -> bool {
        self.running.as_deref() == Some(k) || self.open.contains_key(k)
    }

    fn any_running(&self) -> bool {
        self.running.is_some() || !self.open.is_empty()
    }

    fn add_playtime(&mut self, k: &str, secs: u64) {
        let p = self.store.prefs(k);
        p.playtime += secs;
        p.last_played = Some(chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string());
    }

    /// Keeps the time of games started from here: notes the one running, and if Truss Launcher is
    /// restarted meanwhile, counts it when it ends. `before` is what was running last time.
    fn track_playing(&mut self, before: &[game_window::Game]) {
        if let Some(k) = self.running.clone() {
            let pid = self.game_pid.load(Ordering::SeqCst);
            if let Some(g) = self.games.iter().find(|g| pid != 0 && g.pid == pid) {
                let now = installs::Playing { install: k, pid, started: g.started };
                if self.store.playing.as_ref() != Some(&now) {
                    self.store.playing = Some(now);
                    self.save();
                }
            }
            return;
        }
        let Some(p) = self.store.playing.clone() else { return };
        let is_it = |g: &game_window::Game| g.pid == p.pid && g.started == p.started;
        if self.games.iter().any(is_it) {
            return;
        }
        // One that ended while Truss Launcher was closed isn't counted: nobody saw when.
        if before.iter().any(is_it) {
            let now = std::time::UNIX_EPOCH.elapsed().map_or(p.started, |d| d.as_secs());
            self.add_playtime(&p.install, now.saturating_sub(p.started));
        }
        self.store.playing = None;
        self.save();
    }

    fn save(&mut self) {
        if let Err(e) = self.store.save() {
            self.status = Some(Status::Error(format!("Couldn't save settings: {e}")));
        }
    }

    fn find(&self, key: &str) -> Option<&Install> {
        self.installs.iter().find(|i| i.key == key)
    }

    /// Why the launcher can't restart right now, if it can't.
    fn busy_reason(&self) -> Option<&'static str> {
        if self.running.is_some() {
            Some("Close the game first: the launcher is timing your playtime.")
        } else if self.updates.values().any(|u| u.handle.is_some() || matches!(u.state, releases::Event::Applying(..))) {
            Some("Wait for the game update to finish.")
        } else if self.downloads.values().any(|d| d.handle.is_some()) {
            Some("Wait for the download to finish, or cancel it.")
        } else if self.jobs.values().any(Job::busy) {
            Some("Wait for the file check or copy to finish.")
        } else {
            None
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let before = self.status.clone();
        let task = self.handle(message);
        if self.status != before {
            self.status_since = self.status.is_some().then(Instant::now);
        }
        task
    }

    /// How visible the status line is: 1 until it's been up a while, then down to 0.
    fn status_alpha(&self) -> f32 {
        let (Some(s), Some(since)) = (&self.status, self.status_since) else { return 1.0 };
        let shown = since.elapsed();
        if shown <= s.hold() {
            return 1.0;
        }
        1.0 - ((shown - s.hold()).as_secs_f32() / STATUS_FADE.as_secs_f32()).min(1.0)
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::StatusTick => {
                if self.status_alpha() <= 0.0 {
                    self.status = None;
                }
                self.copied_at.retain(|_, t| t.elapsed() < COPIED_FOR);
            }
            Message::CheckSelfUpdate => {
                self.self_update = SelfUpdate::Checking { manual: true };
                return Task::perform(self_update::check(), Message::SelfUpdateChecked);
            }
            Message::SelfUpdateChecked(r) => {
                let manual = matches!(self.self_update, SelfUpdate::Checking { manual: true });
                self.self_update = match r {
                    Ok(Some(rel)) => SelfUpdate::Available(rel),
                    Ok(None) if manual => SelfUpdate::UpToDate,
                    Err(e) if manual => SelfUpdate::Failed(e),
                    // A quiet check at start-up says nothing when there's nothing to say.
                    _ => SelfUpdate::Idle,
                };
            }
            Message::InstallSelfUpdate => {
                let SelfUpdate::Available(rel) = &self.self_update else { return Task::none() };
                let rel = rel.clone();
                self.self_update = SelfUpdate::Installing(rel.clone(), 0.0);
                return Task::run(self_update::install(rel), Message::SelfUpdateEvent);
            }
            Message::SelfUpdateEvent(e) => match e {
                self_update::Event::Progress(p) => {
                    if let SelfUpdate::Installing(_, f) = &mut self.self_update {
                        *f = p;
                    }
                }
                self_update::Event::Done(r) => {
                    let version = match &self.self_update {
                        SelfUpdate::Installing(rel, _) => rel.version.clone(),
                        _ => String::new(),
                    };
                    self.self_update = match r {
                        Ok(()) => SelfUpdate::Ready(version),
                        Err(e) => SelfUpdate::Failed(e),
                    };
                }
            },
            Message::RestartForUpdate => {
                if self.busy_reason().is_none() {
                    self_update::restart();
                }
            }
            Message::DismissSelfUpdate => {
                if !matches!(self.self_update, SelfUpdate::Installing(..) | SelfUpdate::Ready(_)) {
                    self.self_update = SelfUpdate::Idle;
                }
            }
            Message::OpenReleasePage(url) => {
                // Only this project's own release pages.
                if url.starts_with("https://github.com/graindead/truss-launcher/")
                    && let Err(e) = open::that(&url)
                {
                    self.status = Some(Status::Error(format!("Couldn't open the release page: {e}")));
                }
            }
            Message::SignIn => {
                self.account_menu = false;
                self.manage_accounts = false;
                if let Some(h) = self.sign_in_task.take() {
                    h.abort();
                }
                self.sign_in = SignIn::Starting;
                self.status = self.accounts.active().map(|s| {
                    Status::Info(format!("To add a different account, sign out on Clone Hero's page in your browser if it signs you straight back in as {}.", s.name()))
                });
                let (task, handle) = Task::run(account::sign_in(), Message::SignInEvent).abortable();
                self.sign_in_task = Some(handle);
                return task;
            }
            Message::SignInEvent(account::Event::Opened(url)) => {
                if let Err(e) = open::that(&url) {
                    self.status = Some(Status::Error(format!("Couldn't open your browser ({e}). Use Open link again.")));
                }
                self.sign_in = SignIn::Waiting { url, shape: String::new() };
            }
            Message::SignInEvent(account::Event::Waiting(shape)) => {
                if let SignIn::Waiting { shape: s, .. } = &mut self.sign_in {
                    *s = shape;
                }
            }
            Message::SignInEvent(account::Event::Done(result)) => {
                self.sign_in = SignIn::Idle;
                self.sign_in_task = None;
                match result {
                    Ok(s) => {
                        let name = s.name();
                        self.accounts.add(s);
                        self.status = Some(match self.accounts.save() {
                            Err(e) => Status::Error(format!("Signed in for now, but it wasn't saved: {e}")),
                            Ok(()) => Status::Info(format!("Signed in as {name}; it's now the active account.")),
                        });
                    }
                    Err(e) => self.status = Some(Status::Error(e)),
                }
            }
            Message::CancelSignIn => {
                if let Some(h) = self.sign_in_task.take() {
                    h.abort();
                }
                self.sign_in = SignIn::Idle;
            }
            Message::OpenSignInLink => {
                if let SignIn::Waiting { url, .. } = &self.sign_in
                    && let Err(e) = open::that(url)
                {
                    self.status = Some(Status::Error(format!("Couldn't open your browser: {e}")));
                }
            }
            Message::SignOut(key) => {
                let Some(s) = self.accounts.remove(&key) else { return Task::none() };
                let _ = self.accounts.save();
                self.status = Some(Status::Info(match self.accounts.active() {
                    Some(now) => format!("Signed out of {}. {} is now the active account.", s.name(), now.name()),
                    None => format!("Signed out of {}. Clone Hero now starts without an account.", s.name()),
                }));
                return Task::perform(account::sign_out(s.session_token), |_| Message::Nothing);
            }
            Message::ToggleAccountMenu => {
                self.account_menu = !self.account_menu;
                self.manage_accounts = false;
            }
            Message::ManageAccounts => {
                self.account_menu = false;
                self.manage_accounts = true;
            }
            Message::CloseOverlays => {
                self.account_menu = false;
                self.manage_accounts = false;
            }
            Message::SignOutAll => {
                let all = std::mem::take(&mut self.accounts.list);
                self.accounts.active = None;
                let _ = self.accounts.save();
                self.manage_accounts = false;
                self.status = Some(Status::Info("Signed out of every account. Clone Hero now starts without one.".into()));
                return Task::batch(all.into_iter().map(|s| Task::perform(account::sign_out(s.session_token), |_| Message::Nothing)));
            }
            Message::UseAccount(key) => {
                self.account_menu = false;
                self.accounts.set_active(key);
                if let Err(e) = self.accounts.save() {
                    self.status = Some(Status::Error(format!("Couldn't save which account to use: {e}")));
                }
            }
            Message::AccountChecked(key, Ok(a)) => {
                // Its key may change with a new name; the active choice follows it.
                let was_active = self.accounts.active.as_deref() == Some(key.as_str());
                if let Some(s) = self.accounts.get_mut(&key)
                    && (a.username.is_some() && a.username != s.username)
                {
                    s.username = a.username;
                    s.account_id = a.account_id.or(s.account_id);
                    let new_key = s.key();
                    if was_active {
                        self.accounts.active = Some(new_key);
                    }
                    let _ = self.accounts.save();
                }
            }
            Message::AccountChecked(key, Err(account::Problem::SignedOut)) => {
                if let Some(s) = self.accounts.remove(&key) {
                    let _ = self.accounts.save();
                    self.status = Some(Status::Info(format!("Clone Hero no longer accepts the sign-in for {}. Sign in again to play online with it.", s.name())));
                }
            }
            // Offline or the server's down: keep the sign-in, it may still work in the game.
            Message::AccountChecked(_, Err(account::Problem::Unknown)) => {}
            Message::GameSignedIn(seen) => {
                self.status = match seen {
                    Some(true) => Some(Status::Info("Clone Hero loaded your account ✓".into())),
                    Some(false) => Some(Status::Error(
                        "Clone Hero started but didn't load your account. Try signing out and in again; if it keeps happening, the game may want the sign-in passed differently.".into(),
                    )),
                    None => None,
                };
            }
            Message::Nothing => {}
            Message::ShowInstalls => self.page = Page::Install,
            Message::ShowVersions => self.page = Page::Versions,
            Message::TitleBar(title_bar::Msg::Close) => {
                self.remember_window();
                return self.title_bar.update(title_bar::Msg::Close);
            }
            Message::TitleBar(title_bar::Msg::Maximized(m)) => {
                // A size or place seen while not maximized is the one to reopen at.
                if !m {
                    if let Some(s) = self.pending_size.take() {
                        self.place.width = s.width;
                        self.place.height = s.height;
                    }
                    if let Some(p) = self.pending_pos.take() {
                        self.place.x = p.x;
                        self.place.y = p.y;
                        self.place.positioned = true;
                    }
                } else {
                    self.pending_size = None;
                    self.pending_pos = None;
                }
                self.place.maximized = m;
                return self.title_bar.update(title_bar::Msg::Maximized(m));
            }
            Message::TitleBar(m) => return self.title_bar.update(m),
            Message::WindowResized(size) => {
                self.pending_size = Some(size);
                return title_bar::TitleBar::check_maximized().map(Message::TitleBar);
            }
            Message::WindowMoved(p) => {
                // A minimized window is moved to about (-32000, -32000): not a place to reopen at.
                if p.x < -10_000.0 || p.y < -10_000.0 {
                    return Task::none();
                }
                self.pending_pos = Some(p);
                return title_bar::TitleBar::check_maximized().map(Message::TitleBar);
            }
            Message::CloseRequested(id) => {
                self.remember_window();
                return iced::window::close(id);
            }
            Message::ShowSettings => self.page = Page::Settings,
            Message::ShowGallery => {
                self.page = Page::Gallery;
                if self.gallery.is_none() {
                    return self.load_gallery();
                }
            }
            Message::RefreshGallery => {
                self.gallery_open = None;
                return self.load_gallery();
            }
            Message::GalleryReady(path, info) => {
                self.gallery_info.insert(path, info);
            }
            Message::GalleryMore => {
                self.gallery_shown += GALLERY_PAGE;
                return self.prepare_shown();
            }
            Message::OpenShot(n) => {
                self.gallery_open = Some(n);
                return self.prepare_shown();
            }
            Message::CloseShot => {
                if self.page == Page::Gallery {
                    self.gallery_open = None;
                }
            }
            Message::ShotStep(d) => {
                // Arrow keys only step through screenshots while one is enlarged on the Gallery tab.
                if self.page != Page::Gallery {
                    return Task::none();
                }
                let visible = self.gallery_visible();
                if let Some(pos) = self.gallery_open.and_then(|n| visible.iter().position(|&v| v == n)) {
                    let next = (pos as i64 + d as i64).clamp(0, visible.len().saturating_sub(1) as i64) as usize;
                    self.gallery_open = Some(visible[next]);
                    // Stepping past the shown ones shows more.
                    if next >= self.gallery_shown {
                        self.gallery_shown = next + 1;
                    }
                    return self.prepare_shown();
                }
            }
            Message::CopyShot(p) => {
                return Task::perform(
                    async move { tokio::task::spawn_blocking(move || clipboard::copy_image(&p)).await.map_err(|e| e.to_string()).and_then(|r| r) },
                    Message::ShotCopied,
                );
            }
            Message::ShotCopied(r) => {
                self.status = Some(match r {
                    Ok(()) => Status::Info("Copied ✓ Paste it into Discord, a chat or an image editor.".into()),
                    Err(e) => Status::Error(format!("Couldn't copy the screenshot: {e}")),
                });
            }
            Message::GallerySearch(q) => {
                self.gallery_search = q;
                self.gallery_shown = GALLERY_PAGE;
                return self.prepare_shown();
            }
            Message::OpenShotFile(p) => {
                if let Err(e) = open::that(&p) {
                    self.status = Some(Status::Error(format!("Couldn't open the screenshot: {e}")));
                }
            }
            Message::ShowShotInFolder(p) => {
                if let Err(e) = gallery::show_in_folder(&p) {
                    self.status = Some(Status::Error(format!("Couldn't open the folder: {e}")));
                }
            }
            Message::ShowNews => {
                self.page = Page::News;
                // Fetched once, the first time the tab opens; Reload fetches again.
                if self.news.is_none() && !self.news_loading {
                    self.news_loading = true;
                    return Task::perform(news::load(), Message::NewsLoaded);
                }
            }
            Message::LoadNews => {
                if !self.news_loading {
                    self.news_loading = true;
                    return Task::perform(news::load(), Message::NewsLoaded);
                }
            }
            Message::NewsLoaded(r) => {
                self.news_loading = false;
                // A failed reload keeps the posts already shown.
                match (&r, &self.news) {
                    (Err(e), Some(Ok(_))) => self.status = Some(Status::Error(e.clone())),
                    _ => {
                        self.news = Some(r);
                        self.news_selected = 0;
                    }
                }
            }
            Message::SelectNews(n) => self.news_selected = n,
            Message::OpenNewsLink(url) => {
                if (url.starts_with("https://") || url.starts_with("http://"))
                    && let Err(e) = open::that(&url)
                {
                    self.status = Some(Status::Error(format!("Couldn't open the link: {e}")));
                }
            }
            Message::ShowPtb(ptb) => self.show_ptb = ptb,
            Message::ThemePicked(name) => {
                let theme = theme_by_name(Some(&name), &self.truss_themes);
                if theme.to_string() != name {
                    return Task::none();
                }
                self.store.theme = (name != themes::rust_theme().to_string()).then_some(name);
                self.save();
                self.icon_preview = icon_handle(&theme);
                self.title_bar.set_icon(app_icon_rgba(&theme));
                let icon = match app_icon(&theme) {
                    Some(icon) => iced::window::oldest().and_then(move |id| iced::window::set_icon(id, icon.clone())),
                    None => Task::none(),
                };
                let pins = pin_icon_task(&theme);
                let frame = frame_task(&theme);
                self.theme = theme;
                return Task::batch([icon, pins, frame]);
            }
            Message::LoadCatalog => {
                self.catalog = None;
                return Task::perform(releases::catalog(), Message::CatalogLoaded);
            }
            Message::CatalogLoaded(c) => self.catalog = Some(c),
            Message::ToggleNotes(tag) => {
                self.notes_open = if self.notes_open.as_ref() == Some(&tag) { None } else { Some(tag) };
            }
            Message::InstallVersion(tag) => {
                let title = "Pick an empty folder (or make a new one) to install this version into";
                return Task::perform(pick_folder(title), move |d| Message::InstallInto(tag, d));
            }
            Message::InstallInto(_, None) => {}
            Message::InstallInto(tag, Some(dest)) => {
                let Some(asset) = self.release(&tag).and_then(|r| r.asset.clone()) else { return Task::none() };
                if self.downloads.get(&tag).is_some_and(|d| d.handle.is_some()) {
                    return Task::none();
                }
                let portable = !self.store.install_normal;
                let (task, handle) = Task::run(releases::install(tag.clone(), asset, dest, portable), {
                    let tag = tag.clone();
                    move |e| Message::Installing(tag.clone(), e)
                })
                .abortable();
                self.downloads.insert(tag, Download { state: releases::Event::Downloading(0, 0), handle: Some(handle) });
                return task;
            }
            Message::Installing(tag, e) => {
                let finished = matches!(e, releases::Event::Installed(_) | releases::Event::Failed(_));
                if let releases::Event::Installed(dest) = &e {
                    let k = installs::key(dest);
                    // Remembered for old builds that don't record their own version.
                    if let Some((v, ptb)) = self.release(&tag).map(|r| (r.version.clone(), r.ptb)) {
                        let p = self.store.prefs(&k);
                        p.installed_version = Some(v);
                        p.installed_channel = Some(if ptb { "ptb" } else { "stable" }.into());
                    }
                    self.store.hidden.retain(|h| *h != k);
                    if !self.store.added.iter().any(|d| installs::key(d) == k) {
                        self.store.added.push(dest.clone());
                    }
                    self.save();
                    self.reload();
                    if let Some(note) = self.give_own_cache(&k) {
                        self.status = Some(Status::Info(note));
                    }
                }
                let d = self.downloads.entry(tag).or_insert(Download { state: e.clone(), handle: None });
                d.state = e;
                if finished {
                    d.handle = None;
                }
            }
            Message::UpdateCheck(k) => {
                let Some(i) = self.find(&k) else { return Task::none() };
                let Some(r) = self.newer_than(i) else { return Task::none() };
                let Some(asset) = r.asset.clone() else { return Task::none() };
                let (tag, to, dir, from) = (r.tag.clone(), r.version.clone(), i.dir.clone(), i.version.clone());
                let (task, handle) = Task::run(update::prepare(tag, asset, dir, from, to), {
                    let k = k.clone();
                    move |e| Message::Updating(k.clone(), e)
                })
                .abortable();
                self.updates.insert(k, Download { state: releases::Event::Downloading(0, 0), handle: Some(handle) });
                return task;
            }
            Message::Updating(k, e) => {
                let waiting = matches!(e, releases::Event::Planned(_) | releases::Event::Updated | releases::Event::Failed(_));
                if let releases::Event::Updated = e {
                    self.reload();
                    let v = self.find(&k).and_then(|i| i.version.clone()).unwrap_or_default();
                    self.status = Some(Status::Info(format!("Updated to {v} ✓ The replaced files are kept, so you can go back.")));
                    self.updates.remove(&k);
                    return Task::none();
                }
                let u = self.updates.entry(k).or_insert(Download { state: e.clone(), handle: None });
                u.state = e;
                if waiting {
                    u.handle = None;
                }
            }
            Message::ConfirmUpdate(k) => {
                if self.is_running(&k) {
                    self.status = Some(Status::Error("Close Clone Hero first: its files can't be replaced while it's running.".into()));
                    return Task::none();
                }
                let Some(Download { state: releases::Event::Planned(plan), .. }) = self.updates.get(&k) else { return Task::none() };
                let plan = plan.clone();
                let task = Task::run(update::apply(plan), {
                    let k = k.clone();
                    move |e| Message::Updating(k.clone(), e)
                });
                // Not cancellable once files start moving: it finishes, or puts everything back.
                self.updates.insert(k, Download { state: releases::Event::Applying(0, 0), handle: None });
                return task;
            }
            Message::CancelUpdate(k) => {
                if let Some(u) = self.updates.remove(&k) {
                    if let Some(h) = u.handle {
                        h.abort();
                    }
                    // Said no to the plan: the ~900 MB download isn't kept around.
                    if let releases::Event::Planned(plan) = u.state {
                        let _ = std::fs::remove_file(&plan.zip);
                    }
                }
            }
            Message::RestoreBackup(path) => {
                let Some(b) = self.installs.iter().flat_map(|i| &i.backups).find(|b| b.path == path).cloned() else { return Task::none() };
                if self.installs.iter().any(|i| b.path.starts_with(&i.dir) && self.is_running(&i.key)) {
                    self.status = Some(Status::Error("Close Clone Hero first: its files can't be replaced while it's running.".into()));
                    return Task::none();
                }
                let back = b.from.clone().unwrap_or_else(|| "the earlier version".into());
                return Task::perform(update::restore(b), move |r| Message::BackupDone(r.map(|_| format!("Went back to {back} ✓"))));
            }
            Message::DeleteBackup(path) => {
                return Task::perform(update::delete_backup(path), |r| Message::BackupDone(r.map(|_| "Backup deleted.".to_string())));
            }
            Message::SetInstallNormal(normal) => {
                self.store.install_normal = normal;
                self.save();
            }
            Message::MakePortable(k) => {
                let Some(dir) = self.find(&k).map(|i| i.dir.clone()) else { return Task::none() };
                self.status = Some(match installs::make_portable(&dir) {
                    Ok(()) => Status::Info("Made portable ✓ Next time it starts, Clone Hero keeps its settings and scores in this folder.".into()),
                    Err(e) => Status::Error(format!("Couldn't make it portable: {e}")),
                });
                self.reload();
            }
            Message::BackupDone(r) => {
                self.reload();
                self.status = Some(match r {
                    Ok(m) => Status::Info(m),
                    Err(e) => Status::Error(e),
                });
            }
            Message::CancelInstall(tag) => {
                if let Some(d) = self.downloads.remove(&tag)
                    && let Some(h) = d.handle
                {
                    h.abort();
                }
                self.status = Some(Status::Info("Stopped. What was downloaded is kept: install again to carry on from there.".into()));
            }
            Message::Refresh => {
                self.status = None;
                self.reload();
            }
            Message::Select(k) => {
                self.selected = Some(k);
                self.page = Page::Install;
            }
            Message::Play(k) => {
                // Not while its song list is being made.
                if self.running.is_some() || self.is_running(&k) || self.cache_jobs.contains_key(&k) {
                    return Task::none();
                }
                let note = self.give_own_cache(&k);
                if self.store.auto_song_cache
                    && let Some((src, dest, folders)) = self.song_cache_job(&k)
                    && song_cache::out_of_date(&src, &dest)
                {
                    // Shown as running while the cache is made, so Play can't be pressed twice.
                    self.running = Some(k.clone());
                    self.cache_jobs.insert(k.clone(), (0, 0));
                    let after = Task::run(convert_song_cache(src, dest, folders), move |e| Message::SongCache(k.clone(), true, e));
                    self.status = note.map(Status::Info);
                    return after;
                }
                let task = self.launch(k);
                self.status = note.map(Status::Info).or(self.status.take());
                return task;
            }
            Message::ConvertSongCache(k) => {
                if self.cache_jobs.contains_key(&k) {
                    return Task::none();
                }
                let Some((src, dest, folders)) = self.song_cache_job(&k) else { return Task::none() };
                self.cache_jobs.insert(k.clone(), (0, 0));
                return Task::run(convert_song_cache(src, dest, folders), move |e| Message::SongCache(k.clone(), false, e));
            }
            Message::SongCache(k, _, CacheEvent::Progress(done, total)) => {
                self.cache_jobs.insert(k, (done, total));
            }
            Message::SongCache(k, play_after, CacheEvent::Done(r)) => {
                self.cache_jobs.remove(&k);
                if play_after {
                    self.running = None;
                    let task = self.launch(k);
                    if let Err(e) = r {
                        self.status = Some(Status::Error(format!("Couldn't make the song list from your default install's, so 4080 may rescan: {e}")));
                    }
                    return task;
                }
                match r {
                    Ok(m) => {
                        self.copied_at.insert(format!("cache:{k}"), Instant::now());
                        self.status = Some(Status::Info(m));
                    }
                    Err(e) => self.status = Some(Status::Error(format!("Couldn't make the song list: {e}"))),
                }
            }
            Message::SetAutoSongCache(on) => {
                self.store.auto_song_cache = on;
                self.save();
            }
            Message::GamesOpen(games) => {
                let before = std::mem::replace(&mut self.games, games);
                self.match_games();
                self.track_playing(&before);
                if self.closing.is_some_and(|pid| self.running.is_none() && !self.games.iter().any(|g| g.pid == pid)) {
                    self.closing = None;
                }
            }
            Message::CloseGame(k) => {
                if self.closing.is_some() || !self.is_running(&k) {
                    return Task::none();
                }
                let pid = self.pid_of(&k);
                if pid == 0 || !game_window::ask_to_close(pid) {
                    self.status = Some(Status::Info("Clone Hero is still starting. Try again in a moment.".into()));
                    return Task::none();
                }
                self.closing = Some(pid);
                return Task::perform(async { tokio::time::sleep(CLOSE_WAIT).await }, move |()| Message::CloseWaited(pid));
            }
            Message::CloseWaited(pid) => {
                if self.closing == Some(pid) {
                    self.closing = None;
                    self.status = Some(Status::Error("Clone Hero hasn't closed yet. Try again, or close it from its own window.".into()));
                }
            }
            Message::Exited(k, r) => {
                self.running = None;
                self.closing = None;
                self.store.playing = None;
                // Gone already: no need to wait for the next look.
                if let Some(pid) = self.open.remove(&k) {
                    self.games.retain(|g| g.pid != pid);
                }
                match r {
                    Ok(secs) => self.add_playtime(&k, secs),
                    Err(e) => self.status = Some(Status::Error(e)),
                }
                self.save();
            }
            Message::Args(s) => {
                if let Some(k) = self.selected.clone() {
                    self.store.prefs(&k).args = s;
                    self.save();
                }
            }
            Message::MakeDefault(k) => {
                self.store.default = Some(k);
                self.save();
            }
            Message::CopyFrom(to, from) => {
                self.copy_from.insert(to, from);
            }
            Message::CopySongs(b) => self.copy_songs = b,
            Message::CopySettings(to) => {
                let (Some(t), Some(f)) = (self.find(&to), self.copy_from.get(&to).and_then(|k| self.find(k))) else { return Task::none() };
                let (Some(dest), Some(src)) = (settings_copy::data_dir(&t.dir, t.portable), settings_copy::data_dir(&f.dir, f.portable)) else {
                    return Task::none();
                };
                let (songs, from_name) = (self.copy_songs, f.label());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || settings_copy::copy(&src, &dest, songs))
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r)
                            .map(|c| {
                                let custom = match c.custom {
                                    0 => String::new(),
                                    1 => " and 1 custom file".into(),
                                    n => format!(" and {n} custom files"),
                                };
                                format!("Copied {from_name}'s settings{custom} ✓ What was replaced is backed up; Undo puts it back.")
                            })
                    },
                    move |r| Message::SettingsCopied(to.clone(), r),
                );
            }
            Message::SettingsCopied(k, r) => {
                if r.is_ok() {
                    self.copied_at.insert(k, Instant::now());
                }
                self.status = Some(match r {
                    Ok(m) => Status::Info(m),
                    Err(e) => Status::Error(format!("Couldn't copy the settings: {e}")),
                });
            }
            Message::UndoSettingsCopy(k) => {
                let Some(dest) = self.find(&k).and_then(|i| settings_copy::data_dir(&i.dir, i.portable)) else { return Task::none() };
                self.status = Some(match settings_copy::undo(&dest) {
                    Ok(()) => Status::Info("Undone ✓ The settings are back to how they were before the copy.".into()),
                    Err(e) => Status::Error(format!("Couldn't undo: {e}")),
                });
            }
            Message::AddSongsFolder(k) => {
                return Task::perform(pick_folder("Pick a songs folder"), move |d| Message::SongsFolderPicked(k.clone(), d));
            }
            Message::SongsFolderPicked(_, None) => {}
            Message::SongsFolderPicked(k, Some(d)) => {
                let Some(data) = self.find(&k).and_then(|i| settings_copy::data_dir(&i.dir, i.portable)) else { return Task::none() };
                let mut list = settings_copy::songs_list(&data);
                let new = d.to_string_lossy().into_owned();
                if let Some(f) = list.iter_mut().find(|f| installs::key(Path::new(&f.path)) == installs::key(&d)) {
                    if f.on {
                        self.status = Some(Status::Info("That folder is already listed.".into()));
                        return Task::none();
                    }
                    f.on = true;
                } else {
                    list.push(settings_copy::SongsFolder { path: new, on: true });
                }
                self.status = Some(match settings_copy::set_songs_list(&data, &list) {
                    Ok(()) => Status::Info("Songs folder added ✓ Scan songs in Clone Hero to pick it up.".into()),
                    Err(e) => Status::Error(e),
                });
            }
            Message::RemoveSongsFolder(k, n) => {
                let Some(data) = self.find(&k).and_then(|i| settings_copy::data_dir(&i.dir, i.portable)) else { return Task::none() };
                let mut list = settings_copy::songs_list(&data);
                if n < list.len() {
                    list.remove(n);
                    self.status = Some(match settings_copy::set_songs_list(&data, &list) {
                        Ok(()) => Status::Info("Songs folder taken off the list ✓ Nothing in it was touched.".into()),
                        Err(e) => Status::Error(e),
                    });
                }
            }
            Message::ToggleSongsFolder(k, n, on) => {
                let Some(data) = self.find(&k).and_then(|i| settings_copy::data_dir(&i.dir, i.portable)) else { return Task::none() };
                let mut list = settings_copy::songs_list(&data);
                if let Some(f) = list.get_mut(n) {
                    f.on = on;
                    self.status = Some(match settings_copy::set_songs_list(&data, &list) {
                        Ok(()) if on => Status::Info("Songs folder on ✓ Scan songs in Clone Hero to pick it up.".into()),
                        Ok(()) => Status::Info("Songs folder off ✓ Its songs leave the game's list at the next scan; the folder stays listed here.".into()),
                        Err(e) => Status::Error(e),
                    });
                }
            }
            Message::LoadMods => {
                self.mods = None;
                return Task::perform(mods::catalog(), Message::ModsLoaded);
            }
            Message::ModsLoaded(c) => self.mods = Some(c),
            Message::ModInstall(k) => {
                let Some(i) = self.find(&k) else { return Task::none() };
                let Some(Ok(c)) = &self.mods else { return Task::none() };
                let Ok(r) = c.for_game(i.version.as_deref()) else { return Task::none() };
                if self.mod_jobs.contains_key(&k) {
                    return Task::none();
                }
                let (task, handle) = Task::run(mods::install(i.dir.clone(), r.clone()), {
                    let k = k.clone();
                    move |e| Message::ModEvent(k.clone(), e)
                })
                .abortable();
                self.mod_jobs.insert(k, Download { state: releases::Event::Downloading(0, 0), handle: Some(handle) });
                return task;
            }
            Message::ModEvent(k, e) => match &e {
                releases::Event::Installed(_) => {
                    self.mod_jobs.remove(&k);
                    self.status = Some(Status::Info("FST installed ✓ It loads the next time Clone Hero starts.".into()));
                }
                releases::Event::Failed(m) => {
                    self.mod_jobs.remove(&k);
                    self.status = Some(Status::Error(format!("Couldn't install FST: {m}")));
                }
                _ => {
                    if let Some(d) = self.mod_jobs.get_mut(&k) {
                        d.state = e;
                    }
                }
            },
            Message::ModOn(k, on) => {
                let Some(dir) = self.find(&k).map(|i| i.dir.clone()) else { return Task::none() };
                self.status = Some(match mods::set_on(&dir, on) {
                    Ok(()) if on => Status::Info("FST is on ✓ It loads the next time Clone Hero starts.".into()),
                    Ok(()) => Status::Info("FST is off ✓ Clone Hero starts without it; turn it back on any time.".into()),
                    Err(e) => Status::Error(e),
                });
            }
            Message::ModRemove(k) => {
                let Some(dir) = self.find(&k).map(|i| i.dir.clone()) else { return Task::none() };
                self.status = Some(match mods::remove(&dir) {
                    Ok(()) => Status::Info("FST removed ✓".into()),
                    Err(e) => Status::Error(e),
                });
            }
            Message::OpenCredit(url) => {
                if let Err(e) = open::that(url) {
                    self.status = Some(Status::Error(format!("Couldn't open {url}: {e}")));
                }
            }
            Message::ModPage => {
                if let Err(e) = open::that(mods::PAGE) {
                    self.status = Some(Status::Error(format!("Couldn't open FST's page: {e}")));
                }
            }
            Message::StartRename(k) => {
                let current = self.find(&k).map(|i| i.label()).unwrap_or_default();
                self.renaming = Some((k, current));
                return iced::widget::operation::focus(RENAME_ID).chain(iced::widget::operation::select_all(RENAME_ID));
            }
            Message::RenameInput(s) => {
                if let Some((_, name)) = &mut self.renaming {
                    *name = s;
                }
            }
            Message::SaveRename => {
                if let Some((k, name)) = self.renaming.take() {
                    let name = name.trim().to_string();
                    let version = self.find(&k).and_then(|i| i.version.clone());
                    // Blank, or just the version again, goes back to showing the version.
                    self.store.prefs(&k).name = (!name.is_empty() && Some(&name) != version.as_ref()).then_some(name);
                    self.save();
                    self.reload();
                }
            }
            Message::CancelRename => self.renaming = None,
            Message::DismissUpdate(k, version) => {
                self.store.prefs(&k).dismissed_update = Some(version);
                self.save();
            }
            Message::AddInstall => return Task::perform(pick_folder("Pick a Clone Hero folder"), Message::Added),
            Message::Added(None) => {}
            Message::Added(Some(dir)) => {
                if !dir.join(installs::EXE).is_file() {
                    self.status = Some(Status::Error(format!("There's no {} in {}", installs::EXE, dir.display())));
                    return Task::none();
                }
                let k = installs::key(&dir);
                self.store.hidden.retain(|h| h != &k);
                if !self.store.added.iter().any(|d| installs::key(d) == k) {
                    self.store.added.push(dir);
                }
                self.save();
                self.reload();
                self.selected = Some(k);
            }
            Message::Remove(k) => {
                self.store.added.retain(|d| installs::key(d) != k);
                if !self.store.hidden.contains(&k) {
                    self.store.hidden.push(k.clone());
                }
                if self.store.default.as_ref() == Some(&k) {
                    self.store.default = None;
                }
                if self.selected.as_ref() == Some(&k) {
                    self.selected = None;
                }
                self.save();
                self.reload();
                self.status = Some(Status::Info("Taken off the list. Nothing was deleted: add the folder again to bring it back.".into()));
            }
            Message::OpenFolder(p) => {
                if let Err(e) = open::that(&p) {
                    self.status = Some(Status::Error(format!("Couldn't open {}: {e}", p.display())));
                }
            }
            Message::Check(k) => {
                let Some((dir, manifest)) = self.find(&k).and_then(|i| Some((i.dir.clone(), i.manifest.clone()?))) else { return Task::none() };
                self.jobs.insert(k.clone(), Job::Checking(0, 0));
                return Task::run(files::check(dir, manifest), move |e| Message::Job(k.clone(), e));
            }
            Message::CopyTo(k) => {
                return Task::perform(pick_folder("Pick an empty folder to copy this version into"), move |d| Message::CopyInto(k, d));
            }
            Message::CopyInto(_, None) => {}
            Message::CopyInto(k, Some(dest)) => {
                let Some((src, manifest)) = self.find(&k).and_then(|i| Some((i.dir.clone(), i.manifest.clone()?))) else { return Task::none() };
                if installs::key(&dest).starts_with(&k) {
                    self.jobs.insert(k, Job::Failed { copy: true, message: "Pick a folder outside this install".into() });
                    return Task::none();
                }
                self.jobs.insert(k.clone(), Job::Copying(0, 0));
                return Task::run(files::copy(src, dest, manifest), move |e| Message::Job(k.clone(), e));
            }
            Message::Job(k, e) => {
                let copy = matches!(self.jobs.get(&k), Some(Job::Copying(..)));
                let job = match e {
                    Event::Progress(d, t) if copy => Job::Copying(d, t),
                    Event::Progress(d, t) => Job::Checking(d, t),
                    Event::Checked(r) => Job::Checked(r),
                    Event::Copied(dest) => {
                        self.store.hidden.retain(|h| *h != installs::key(&dest));
                        self.store.added.push(dest.clone());
                        self.save();
                        self.reload();
                        Job::Copied(dest)
                    }
                    Event::Failed(message) => Job::Failed { copy, message },
                };
                self.jobs.insert(k, job);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        // Right of the tabs: who's signed in, and Play for the default install.
        let mut actions = row![].spacing(10).align_y(Alignment::Center);
        if let Some(d) = self.store.default.as_deref().and_then(|k| self.find(k)).filter(|i| i.exists) {
            let (verb, press) = self.play_button(d);
            let label = format!("{verb} {}", d.name.as_deref().or(d.version.as_deref()).unwrap_or("default"));
            actions = actions.push(
                button(text(label).size(12).font(BOLD))
                    .padding([5, 14])
                    .style(button::primary)
                    .on_press_maybe(press),
            );
        }

        actions = actions.push(self.account_view());

        let content: Element<'_, Message> = match self.page {
            Page::Versions => pane(self.versions_view()),
            Page::Settings => pane(self.settings_view()),
            Page::News => self.news_view(),
            Page::Gallery => self.gallery_view(),
            Page::Install => {
                let quiet = |label: &'static str, m: Message| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press(m);
                let list_head = row![
                    text("Installs").size(12).font(BOLD).style(style::muted_text),
                    space().width(Length::Fill),
                    quiet("Refresh", Message::Refresh),
                    quiet("Add…", Message::AddInstall),
                ]
                .spacing(2)
                .align_y(Alignment::Center)
                .padding(iced::Padding { top: 4.0, right: 4.0, bottom: 0.0, left: 12.0 });
                let list = Column::with_children(self.installs.iter().map(|i| self.list_row(i))).spacing(4).padding(iced::Padding { top: 0.0, right: 6.0, bottom: 6.0, left: 6.0 });
                let sidebar = sidebar(list_head.into(), list.into());
                let detail = match self.selected.as_deref().and_then(|k| self.find(k)) {
                    Some(i) => self.detail(i),
                    None => column![
                        text("No Clone Hero installs found").size(16).font(BOLD),
                        hint("Add one with Add…, or download one from the Download tab."),
                    ]
                    .spacing(6)
                    .into(),
                };
                row![sidebar, pane(detail)].spacing(20).into()
            }
        };

        let mut page = column![].spacing(12).height(Length::Fill).padding(iced::Padding { top: 8.0, right: 16.0, bottom: 0.0, left: 16.0 });
        // On Settings, the update shows in its own section instead.
        if let Some(banner) = self.self_update_view().filter(|_| self.page != Page::Settings) {
            page = page.push(banner);
        }
        page = page.push(content);
        // The status line always has room for one line, so the page doesn't change size when a
        // message comes and goes (a long one can still take two lines).
        let mut status_line = row![space().height(Length::Fixed(STATUS_LINE))].width(Length::Fill).padding(iced::Padding { top: 5.0, right: 16.0, bottom: 7.0, left: 16.0 });
        if let Some(s) = &self.status {
            let alpha = self.status_alpha();
            let (m, base): (&String, fn(&Theme) -> iced::widget::text::Style) = match s {
                Status::Info(m) => (m, style::muted_text),
                Status::Error(m) => (m, style::bad_text),
            };
            status_line = status_line.push(text(m).size(12).width(Length::Fill).style(move |t: &Theme| {
                let mut st = base(t);
                st.color = st.color.map(|c| iced::Color { a: c.a * alpha, ..c });
                st
            }));
        }
        // A thin footer under the page: the message, with a little room above and below.
        let page = container(column![page, status_line]).width(Length::Fill).height(Length::Fill);
        let window = column![self.title_bar.view(self.tabs(), actions.into(), Message::TitleBar), page].into();
        let framed = self.title_bar.frame(window, Message::TitleBar);
        // A click outside the menu or window closes it. The menu sits inside the click area and
        // swallows its own clicks (opaque), so only clicks elsewhere reach it.
        let overlay = |content: Element<'static, Message>, dim: bool| -> Element<'static, Message> {
            iced::widget::mouse_area(container(content).width(Length::Fill).height(Length::Fill).style(move |_: &Theme| container::Style {
                background: dim.then(|| iced::Color { a: 0.45, ..iced::Color::BLACK }.into()),
                ..Default::default()
            }))
            .on_press(Message::CloseOverlays)
            .into()
        };
        if self.account_menu {
            // Under the account button, which sits just left of the window buttons.
            let menu = container(iced::widget::opaque(self.account_menu_view())).align_right(Length::Fill).padding(iced::Padding { top: 40.0, right: 146.0, ..Default::default() });
            return iced::widget::stack![framed, overlay(menu.into(), false)].into();
        }
        if self.manage_accounts {
            let dialog = container(iced::widget::opaque(self.manage_accounts_view())).center(Length::Fill);
            return iced::widget::stack![framed, overlay(dialog.into(), true)].into();
        }
        framed
    }

    /// The account button's menu, in Truss's style: the accounts (the active one tinted with the
    /// accent, as a selected row is), then "Manage accounts…".
    fn account_menu_view(&self) -> Element<'static, Message> {
        let mut col = column![container(text("Play as").size(11).style(style::muted_text)).padding([2, 4])].spacing(2).padding(6).width(230);
        for s in &self.accounts.list {
            let active = self.accounts.active.as_deref() == Some(s.key().as_str());
            let mut r = row![text(s.name()).size(13)].spacing(8).align_y(Alignment::Center);
            if active {
                r = r.push(space().width(Length::Fill)).push(text("active").size(11).style(style::accent_text));
            }
            col = col.push(button(r).width(Length::Fill).padding([7, 10]).style(style::list_item(active)).on_press_maybe((!active).then(|| Message::UseAccount(Some(s.key())))));
        }
        col = col
            .push(container(container(space().height(1)).width(Length::Fill).style(|t: &Theme| container::Style { background: Some(style::hairline(t).into()), ..Default::default() })).padding([4, 4]))
            .push(button(text("Manage accounts…").size(13)).width(Length::Fill).padding([7, 10]).style(style::list_item(false)).on_press(Message::ManageAccounts));
        container(col).style(style::popup).into()
    }

    /// The Manage Accounts window, laid out like Truss's own panels: a bold title and a muted
    /// hint, the accounts as rows (the active one tinted), and plain worded buttons.
    fn manage_accounts_view(&self) -> Element<'static, Message> {
        let mut list = column![].spacing(4);
        for s in &self.accounts.list {
            let key = s.key();
            let active = self.accounts.active.as_deref() == Some(key.as_str());
            let mut name = row![text(s.name()).size(14).font(BOLD)].spacing(8).align_y(Alignment::Center);
            if active {
                name = name.push(text("active").size(11).style(style::accent_text));
            }
            let pick = button(name).width(Length::Fill).padding([8, 10]).style(style::list_item(active)).on_press_maybe((!active).then(|| Message::UseAccount(Some(key.clone()))));
            let out = button(text("Sign out").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::SignOut(key));
            list = list.push(row![pick, out].spacing(6).align_y(Alignment::Center));
        }
        if self.accounts.list.is_empty() {
            list = list.push(hint("No accounts signed in. Clone Hero starts without one."));
        }
        let busy = !matches!(self.sign_in, SignIn::Idle);
        // Only worth offering with more than one account.
        let sign_out_all: Element<'static, Message> = if self.accounts.list.len() > 1 {
            button(text("Sign out of all").size(12).style(style::bad_text)).padding([4, 8]).style(style::subtle).on_press(Message::SignOutAll).into()
        } else {
            space().width(0).into()
        };
        let card = column![
            text("Accounts").size(20).font(BOLD),
            list,
            row![
                button(text("Add account").size(13)).padding([6, 14]).style(button::primary).on_press_maybe((!busy).then_some(Message::SignIn)),
                sign_out_all,
                space().width(Length::Fill),
                small("Close", Some(Message::CloseOverlays)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(16)
        .padding(20)
        .width(420);
        container(card).style(style::dialog).into()
    }

    /// The banner about a newer Truss Launcher, when there's something to say.
    fn self_update_view(&self) -> Option<Element<'_, Message>> {
        let quiet = |label: &'static str, m: Option<Message>| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press_maybe(m);
        let line: Element<'_, Message> = match &self.self_update {
            // A check from Settings answers there; nothing to say up here.
            SelfUpdate::Idle | SelfUpdate::Checking { .. } | SelfUpdate::UpToDate => return None,
            SelfUpdate::Failed(e) => row![
                text(format!("Couldn't update Truss Launcher: {e}")).size(13).style(style::bad_text),
                space().width(Length::Fill),
                quiet("OK", Some(Message::DismissSelfUpdate)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            SelfUpdate::Available(rel) => row![
                text(format!("Truss Launcher {} is out (you have {}).", rel.version, self_update::current_version())).size(13).font(BOLD),
                space().width(Length::Fill),
                quiet("What's new", Some(Message::OpenReleasePage(rel.page_url.clone()))),
                quiet("Later", Some(Message::DismissSelfUpdate)),
                button(text("Update").size(13)).padding([6, 14]).style(button::primary).on_press(Message::InstallSelfUpdate),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
            SelfUpdate::Installing(rel, p) => column![
                text(format!("Downloading Truss Launcher {}…", rel.version)).size(13),
                progress_bar(0.0..=1.0, *p).girth(6),
            ]
            .spacing(6)
            .into(),
            SelfUpdate::Ready(v) => {
                let busy = self.busy_reason();
                let mut r = row![text(format!("Truss Launcher {v} is installed. Restart to use it.")).size(13).style(style::good_text), space().width(Length::Fill)]
                    .spacing(8)
                    .align_y(Alignment::Center);
                if let Some(why) = busy {
                    r = r.push(text(why).size(12).style(style::muted_text));
                }
                r.push(button(text("Restart").size(13)).padding([6, 14]).style(button::primary).on_press_maybe(busy.is_none().then_some(Message::RestartForUpdate))).into()
            }
        };
        Some(container(line).padding([10, 14]).width(Length::Fill).style(style::panel).into())
    }

    /// The Settings page's Truss Launcher section: the version, Check for updates, and what the
    /// check found, all in one place (the banner isn't shown on this page).
    fn self_update_settings(&self) -> Element<'_, Message> {
        let current = self_update::current_version();
        let check = |label: &'static str, enabled: bool| small(label, enabled.then_some(Message::CheckSelfUpdate));
        let primary = |label: String, m: Option<Message>| button(text(label).size(13)).padding([6, 14]).style(button::primary).on_press_maybe(m);
        let mut top = row![text(format!("Truss Launcher {current}")).size(13), space().width(Length::Fill)].spacing(8).align_y(Alignment::Center);
        let mut below: Option<Element<'_, Message>> = None;
        match &self.self_update {
            SelfUpdate::Idle | SelfUpdate::Checking { manual: false } => top = top.push(check("Check for updates", !matches!(self.self_update, SelfUpdate::Checking { .. }))),
            SelfUpdate::Checking { manual: true } => top = top.push(text("Checking…").size(13).style(style::muted_text)).push(check("Check for updates", false)),
            SelfUpdate::UpToDate => top = top.push(text("Up to date ✓").size(13).style(style::good_text)).push(check("Check again", true)),
            SelfUpdate::Failed(e) => {
                top = top.push(check("Try again", true));
                below = Some(text(format!("Couldn't update: {e}")).size(12).style(style::bad_text).into());
            }
            SelfUpdate::Available(rel) => {
                top = top
                    .push(text(format!("{} is out", rel.version)).size(13).font(BOLD))
                    .push(button(text("What's new").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::OpenReleasePage(rel.page_url.clone())))
                    .push(primary(format!("Update to {}", rel.version), Some(Message::InstallSelfUpdate)));
            }
            SelfUpdate::Installing(rel, p) => {
                top = top.push(text(format!("Downloading {}…", rel.version)).size(13).style(style::muted_text));
                below = Some(progress_bar(0.0..=1.0, *p).girth(6).into());
            }
            SelfUpdate::Ready(v) => {
                let busy = self.busy_reason();
                top = top.push(text(format!("{v} is installed")).size(13).style(style::good_text));
                if let Some(why) = busy {
                    top = top.push(text(why).size(12).style(style::muted_text));
                }
                top = top.push(primary("Restart".into(), busy.is_none().then_some(Message::RestartForUpdate)));
            }
        }
        let mut c = column![top].spacing(6);
        if let Some(b) = below {
            c = c.push(b);
        }
        c.into()
    }

    fn settings_view(&self) -> Element<'_, Message> {
        let current = self.theme.to_string();
        let swatches = |list: Vec<Theme>| -> Element<'_, Message> {
            iced::widget::Row::with_children(list.into_iter().map(|t| theme_swatch(t, &current))).spacing(8).wrap().vertical_spacing(8).into()
        };
        let ours: Vec<Theme> = themes::all().into_iter().take(themes::all().len() - Theme::ALL.len()).collect();
        let mut theme_col = column![
            row![
                text(format!("Theme: {current}")).size(14).font(BOLD).width(Length::Fill),
            ]
            .push(match self.icon_preview.clone() {
                Some(h) => Element::from(iced::widget::image(h).width(56).height(56)),
                None => space().width(0).into(),
            })
            .spacing(12)
            .align_y(Alignment::Center),
            text("Truss").size(12).style(style::muted_text),
            swatches(ours),
            text("Iced").size(12).style(style::muted_text),
            swatches(Theme::ALL.to_vec()),
        ]
        .spacing(10);
        if !self.truss_themes.is_empty() {
            theme_col = theme_col.push(text("Made in Truss").size(12).style(style::muted_text)).push(swatches(self.truss_themes.clone()));
        }

        let about = self.self_update_settings();

        column![
            text("Settings").size(22).font(BOLD),
            section("Appearance", theme_col),
            section("Clone Hero 1.0.0.4080", self.auto_song_cache_view()),
            section("Truss Launcher", about),
            section("Credits", credits_view()),
        ]
        .spacing(16)
        .padding([4, 8])
        .into()
    }

    fn auto_song_cache_view(&self) -> Element<'_, Message> {
        let on = self.store.auto_song_cache;
        column![
            row![
                text("Convert song cache before playing").size(13).width(Length::Fill),
                iced::widget::toggler(on).on_toggle(Message::SetAutoSongCache).size(20),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .into()
    }

    fn release(&self, tag: &str) -> Option<&releases::Release> {
        self.catalog.as_ref()?.as_ref().ok()?.releases.iter().find(|r| r.tag == tag)
    }

    /// A downloadable version newer than this install, on its channel.
    fn newer_than(&self, i: &Install) -> Option<&releases::Release> {
        let catalog = self.catalog.as_ref()?.as_ref().ok()?;
        let ptb = i.channel.as_deref().is_some_and(|c| c.eq_ignore_ascii_case("ptb")) || i.tag.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("ptb"));
        let newest = catalog.newest(ptb)?;
        (installs::version_order(&Some(newest.version.clone())) > installs::version_order(&i.version)).then_some(newest)
    }

    fn versions_view(&self) -> Element<'_, Message> {
        let mut col = column![
            row![text("Download a version").size(22).font(BOLD), space().width(Length::Fill), small("Reload", Some(Message::LoadCatalog))].align_y(Alignment::Center),
        ]
        .spacing(14)
        .padding([4, 8]);
        let normal = self.store.install_normal;
        let pick = |label: &'static str, chosen: bool, m: Message| button(text(label).size(13)).padding([5, 12]).style(style::choice(chosen)).on_press(m);
        col = col.push(
            column![
                row![
                    text("Install as").size(13),
                    pick("Portable", !normal, Message::SetInstallNormal(false)),
                    pick("Normal", normal, Message::SetInstallNormal(true)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6),
        );

        let ptb = self.show_ptb;
        col = col.push(
            column![
                row![
                    text("Channel").size(13),
                    pick("Stable", !ptb, Message::ShowPtb(false)),
                    pick("PTB", ptb, Message::ShowPtb(true)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6),
        );

        let catalog = match &self.catalog {
            None => return col.push(hint("Loading the list from GitHub…")).into(),
            Some(Err(e)) => return col.push(text(e.clone()).size(13).style(style::bad_text)).into(),
            Some(Ok(c)) => c,
        };
        // Installed versions, with and without their tag ("1.0.0.4080" and "1.0.0.4080-patch").
        let have: Vec<String> = self.installs.iter().filter_map(|i| i.version.clone()).chain(self.installs.iter().filter_map(|i| Some(format!("{}-{}", i.version.as_deref()?, i.tag.as_deref()?)))).collect();
        let mut skipped = 0;
        let mut shown = 0;
        for r in catalog.releases.iter().filter(|r| r.ptb == ptb) {
            let Some(asset) = &r.asset else {
                skipped += 1;
                continue;
            };
            col = col.push(self.release_row(r, asset, have.contains(&r.version)));
            shown += 1;
        }
        if shown == 0 {
            col = col.push(hint(if ptb { "No PTB versions to download right now." } else { "No stable versions to download right now." }));
        }
        if skipped > 0 {
            col = col.push(hint(format!("{skipped} older versions are installers rather than archives, so they aren't listed.")));
        }
        col.into()
    }

    fn release_row<'a>(&'a self, r: &'a releases::Release, asset: &releases::Asset, installed: bool) -> Element<'a, Message> {
        let download = self.downloads.get(&r.tag);
        let busy = download.is_some_and(|d| d.handle.is_some());
        let mut top = row![
            text(r.version.as_str()).size(15).font(BOLD),
            container(text(if r.ptb { "ptb" } else { "stable" }).size(11)).padding([1, 6]).style(style::badge),
            text(r.date.as_str()).size(12).style(style::muted_text),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if installed {
            top = top.push(text("installed").size(12).style(style::good_text));
        }
        top = top.push(space().width(Length::Fill));
        if !r.notes.is_empty() {
            let open = self.notes_open.as_deref() == Some(r.tag.as_str());
            top = top.push(button(text(if open { "Hide notes" } else { "Notes" }).size(12)).padding([4, 8]).style(style::subtle).on_press(Message::ToggleNotes(r.tag.clone())));
        }
        let size = match asset.kind {
            releases::Kind::Zip => format!("{} MB", asset.size / (1 << 20)),
            releases::Kind::Official => "official launcher only for now".into(),
            releases::Kind::Installer => format!("{} MB · installer", asset.size / (1 << 20)),
            k => format!("{} MB · {}", asset.size / (1 << 20), k.ext()),
        };
        if asset.sha256.is_none() && asset.kind != releases::Kind::Official {
            top = top.push(
                iced::widget::tooltip(
                    text("unchecked").size(12).style(style::warn_text),
                    container(text("GitHub has no checksum for this file, so the download can't be checked before it's unpacked.").size(11)).padding([4, 8]).max_width(280).style(style::popup),
                    iced::widget::tooltip::Position::Bottom,
                ),
            );
        }
        top = top.push(text(size).size(12).style(style::muted_text));
        top = top.push(if busy {
            small("Cancel", Some(Message::CancelInstall(r.tag.clone())))
        } else if asset.kind == releases::Kind::Official {
            // Where Clone Hero's server keeps the files isn't known yet (official.rs).
            button(text("Install…").size(13)).padding([6, 12]).style(button::primary).into()
        } else {
            button(text("Install…").size(13)).padding([6, 12]).style(button::primary).on_press(Message::InstallVersion(r.tag.clone())).into()
        });

        let mut c = column![top].spacing(8);
        if let Some(d) = download {
            c = c.push(match &d.state {
                releases::Event::Downloading(done, total) if asset.kind == releases::Kind::Official => {
                    let mb = |b: u64| b / (1 << 20);
                    progress_mb(format!("Downloading and checking each file… {} of {} MB", mb(*done), mb(*total)), *done, *total)
                }
                releases::Event::Downloading(done, total) => {
                    let mb = |b: u64| b / (1 << 20);
                    progress_mb(format!("Downloading… {} of {} MB", mb(*done), mb(*total)), *done, *total)
                }
                releases::Event::Checking if asset.sha256.is_none() => hint("GitHub has no checksum for this one, so it can't be checked…"),
                releases::Event::Checking => hint("Checking the download against GitHub's checksum…"),
                releases::Event::RunningInstaller => hint("Running Clone Hero's installer in the background (no admin needed)…"),
                releases::Event::Unpacking(done, total) if asset.kind == releases::Kind::Installer => {
                    progress(format!("Copying and checking against Clone Hero's file list… {done} of {total} files"), *done, *total)
                }
                releases::Event::Unpacking(done, total) => progress(format!("Unpacking… {done} of {total} files"), *done, *total),
                releases::Event::Installed(dest) => text(format!("Installed in {} ✓ It's in your list.", dest.display())).size(13).style(style::good_text).into(),
                releases::Event::Failed(e) => text(e.clone()).size(13).style(style::bad_text).into(),
                // Update-only steps; installs never send them.
                _ => space().height(0).into(),
            });
        }
        if self.notes_open.as_deref() == Some(r.tag.as_str()) {
            let notes: String = r.notes.chars().take(3000).collect();
            c = c.push(text(notes).size(12).style(style::muted_text));
        }
        container(c).padding([10, 14]).width(Length::Fill).style(style::panel).into()
    }

    /// Who's signed in, or the button to sign in.
    fn account_view(&self) -> Element<'_, Message> {
        let quiet = |label: &'static str, m: Message| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press(m);
        match (&self.accounts.active(), &self.sign_in) {
            (_, SignIn::Starting) => text("Starting sign-in…").size(13).style(style::muted_text).into(),
            (_, SignIn::Waiting { shape, .. }) => {
                let waiting = text("Finish signing in in your browser…").size(13).style(style::accent_text);
                // Hover shows the server's latest status reply (its form only), for when a sign-in stalls.
                let waiting = iced::widget::tooltip(
                    waiting,
                    container(text(if shape.is_empty() { "Waiting for Clone Hero's reply".to_string() } else { format!("Status: {shape}") }).size(11))
                        .padding([4, 8])
                        .style(style::popup),
                    iced::widget::tooltip::Position::Bottom,
                );
                row![waiting, quiet("Open link again", Message::OpenSignInLink), quiet("Cancel", Message::CancelSignIn)]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into()
            }
            (_, SignIn::Idle) if self.accounts.list.is_empty() => small("Sign in", Some(Message::SignIn)),
            (_, SignIn::Idle) => {
                // The active account (or none); its menu switches, adds and manages accounts.
                let name = self.accounts.active().map_or("No account".to_string(), |s| s.name());
                button(row![text(name).size(13), icon('\u{E70D}', 8).style(style::muted_text)].spacing(8).align_y(Alignment::Center))
                    .padding([5, 10])
                    .style(style::choice(self.account_menu))
                    .on_press(Message::ToggleAccountMenu)
                    .into()
            }
        }
    }

    /// Lists every install's screenshots and starts on the thumbnails.
    fn load_gallery(&mut self) -> Task<Message> {
        let mut folders: Vec<PathBuf> = Vec::new();
        for i in &self.installs {
            if let Some(d) = settings_copy::data_dir(&i.dir, i.portable).map(|d| d.join("Screenshots"))
                && !folders.iter().any(|f| installs::key(f) == installs::key(&d))
            {
                folders.push(d);
            }
        }
        self.gallery = Some(gallery::list(&folders));
        self.gallery_shown = GALLERY_PAGE;
        self.prepare_shown()
    }

    /// Makes the thumbnails the grid (and the enlarged screenshot) need, in the background.
    fn prepare_shown(&mut self) -> Task<Message> {
        let Some(list) = &self.gallery else { return Task::none() };
        let mut todo: Vec<gallery::Shot> = Vec::new();
        if let Some(s) = self.gallery_open.and_then(|n| list.get(n)) {
            todo.push(s.clone());
        }
        todo.extend(self.gallery_visible().into_iter().take(self.gallery_shown).map(|n| list[n].clone()));
        todo.retain(|s| !self.gallery_info.contains_key(&s.path));
        todo.dedup_by(|a, b| a.path == b.path);
        if let Some(h) = self.gallery_job.take() {
            h.abort();
        }
        if todo.is_empty() {
            return Task::none();
        }
        let (task, handle) = Task::run(gallery::prepare_all(todo), |(p, r)| Message::GalleryReady(p, r)).abortable();
        self.gallery_job = Some(handle);
        task
    }

    /// Whether a screenshot's song name has the search text in it.
    fn gallery_matches(&self, s: &gallery::Shot) -> bool {
        let q = self.gallery_search.trim().to_lowercase();
        q.is_empty() || s.title().to_lowercase().contains(&q)
    }

    /// The screenshots the grid shows (places in the full list), newest first.
    fn gallery_visible(&self) -> Vec<usize> {
        let Some(list) = &self.gallery else { return Vec::new() };
        list.iter().enumerate().filter(|(_, s)| self.gallery_matches(s)).map(|(n, _)| n).collect()
    }

    /// The Gallery tab: a grid of screenshots, or one enlarged.
    fn gallery_view(&self) -> Element<'_, Message> {
        let Some(list) = &self.gallery else { return pane(hint("Looking for screenshots…")) };
        let visible = self.gallery_visible();
        if let Some(n) = self.gallery_open
            && let Some(shot) = list.get(n)
        {
            let pos = visible.iter().position(|&v| v == n).unwrap_or(0);
            return self.shot_view(pos, visible.len().max(1), shot);
        }
        let filtering = !self.gallery_search.trim().is_empty();
        let count = if filtering {
            format!("{} of {} screenshots", gallery::grouped(visible.len() as i32), gallery::grouped(list.len() as i32))
        } else if list.len() == 1 {
            "1 screenshot".to_string()
        } else {
            format!("{} screenshots", gallery::grouped(list.len() as i32))
        };
        let search = self.gallery_search.clone();
        let head = move || {
            column![
                row![
                    text("Screenshots").size(22).font(BOLD),
                    text(count.clone()).size(13).style(style::muted_text),
                    space().width(Length::Fill),
                    small("Refresh", Some(Message::RefreshGallery)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                row![
                    text_input("Search songs", &search).on_input(Message::GallerySearch).padding([6, 10]).size(13).width(280),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
        };
        if list.is_empty() {
            return pane(column![head(), hint("No screenshots yet.")].spacing(14).into());
        }
        // As many columns as fit, each stretched so the row fills the width evenly.
        iced::widget::responsive(move |size| {
            const GAP: f32 = 12.0;
            const MIN: f32 = 230.0;
            // The pane's padding (8 a side) and its scrollbar (6 + 12 apart).
            let width = (size.width - 16.0 - 18.0).max(MIN);
            let cols = ((width + GAP) / (MIN + GAP)).floor().max(1.0) as usize;
            let card = (width - GAP * (cols - 1) as f32) / cols as f32;
            let shown: Vec<(usize, &gallery::Shot)> = visible.iter().take(self.gallery_shown).map(|&n| (n, &list[n])).collect();
            let rows = shown.chunks(cols).map(|chunk| {
                let mut r = row![].spacing(GAP);
                for (n, s) in chunk {
                    r = r.push(self.shot_card(*n, s, card));
                }
                r.into()
            });
            let mut col = column![head(), Column::with_children(rows).spacing(GAP)].spacing(14).padding([4, 8]);
            if visible.is_empty() && filtering {
                col = col.push(hint("No screenshots match."));
            }
            if visible.len() > self.gallery_shown {
                col = col.push(
                    container(small_owned(format!("Show more ({} of {})", self.gallery_shown, gallery::grouped(visible.len() as i32)), Some(Message::GalleryMore))).center_x(Length::Fill),
                );
            }
            pane(col.into())
        })
        .into()
    }

    /// A screenshot in the grid, `w` wide (the card's padding included).
    fn shot_card<'a>(&'a self, n: usize, s: &'a gallery::Shot, w: f32) -> Element<'a, Message> {
        let w = w - 12.0;
        let h = w * 9.0 / 16.0;
        let picture: Element<'a, Message> = match self.gallery_info.get(&s.path) {
            Some(Ok(info)) => iced::widget::image(iced::widget::image::Handle::from_path(&info.thumb)).width(w).height(h).content_fit(iced::ContentFit::Cover).into(),
            Some(Err(_)) => container(text("Couldn't open").size(12).style(style::muted_text)).center_x(w).center_y(h).into(),
            None => container(text("…").size(14).style(style::muted_text)).center_x(w).center_y(h).into(),
        };
        let (title, sub) = (s.title(), s.when());
        let card = button(
            column![
                picture,
                text(title).size(13).font(BOLD).wrapping(iced::widget::text::Wrapping::None),
                text(sub).size(11).style(style::muted_text).wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(4)
            .width(w)
            .clip(true),
        )
        .padding(6)
        .style(style::list_item(false))
        .on_press(Message::OpenShot(n));
        // Right-click copies it, ready to paste into Discord.
        iced::widget::mouse_area(card).on_right_press(Message::CopyShot(s.path.clone())).into()
    }

    /// One screenshot, big.
    fn shot_view<'a>(&'a self, n: usize, total: usize, s: &'a gallery::Shot) -> Element<'a, Message> {
        let quiet = |label: &'static str, m: Option<Message>| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press_maybe(m);
        let bar = row![
            small("← All screenshots", Some(Message::CloseShot)),
            text(format!("{} of {}", n + 1, gallery::grouped(total as i32))).size(12).style(style::muted_text),
            space().width(Length::Fill),
            quiet("‹ Newer", (n > 0).then_some(Message::ShotStep(-1))),
            quiet("Older ›", (n + 1 < total).then_some(Message::ShotStep(1))),
            quiet("Copy", Some(Message::CopyShot(s.path.clone()))),
            quiet("Open", Some(Message::OpenShotFile(s.path.clone()))),
            quiet("Show in folder", Some(Message::ShowShotInFolder(s.path.clone()))),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let picture = iced::widget::mouse_area(iced::widget::image(iced::widget::image::Handle::from_path(&s.path)).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain))
            .on_right_press(Message::CopyShot(s.path.clone()));
        let caption = row![text(s.title()).size(16).font(BOLD), text(s.when()).size(12).style(style::muted_text)].spacing(10).align_y(Alignment::Center);
        column![bar, caption, picture].spacing(10).height(Length::Fill).into()
    }

    /// The News tab: posts on the left, the one picked on the right.
    fn news_view(&self) -> Element<'_, Message> {
        let quiet = |label: &'static str, m: Option<Message>| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press_maybe(m);
        let head = row![
            text("News").size(12).font(BOLD).style(style::muted_text),
            space().width(Length::Fill),
            quiet(if self.news_loading { "Loading…" } else { "Reload" }, (!self.news_loading).then_some(Message::LoadNews)),
        ]
        .align_y(Alignment::Center)
        .padding(iced::Padding { top: 4.0, right: 4.0, bottom: 0.0, left: 12.0 });
        let posts = match &self.news {
            Some(Ok(p)) => p,
            Some(Err(e)) => {
                return pane(
                    column![
                        text("Couldn't load the news").size(16).font(BOLD),
                        hint(e.clone()),
                        small(if self.news_loading { "Loading…" } else { "Try again" }, (!self.news_loading).then_some(Message::LoadNews)),
                    ]
                    .spacing(8)
                    .into(),
                );
            }
            None => return pane(hint("Loading Clone Hero's news…")),
        };
        let list = Column::with_children(posts.iter().enumerate().map(|(n, p)| {
            button(column![text(p.title.as_str()).size(13).font(BOLD), text(nice_date(&p.date)).size(11).style(style::muted_text)].spacing(2))
                .width(Length::Fill)
                .padding([8, 10])
                .style(style::list_item(n == self.news_selected))
                .on_press(Message::SelectNews(n))
                .into()
        }))
        .spacing(4)
        .padding(iced::Padding { top: 0.0, right: 6.0, bottom: 6.0, left: 6.0 });
        let sidebar = sidebar(head.into(), list.into());
        let detail: Element<'_, Message> = match posts.get(self.news_selected) {
            Some(p) => self.news_post(p),
            None => hint("There's no news right now."),
        };
        row![sidebar, pane(detail)].spacing(20).into()
    }

    fn news_post<'a>(&self, p: &'a news::Post) -> Element<'a, Message> {
        let accent = style::accent(&self.theme);
        let code_bg = Some(iced::Background::Color(iced::Color { a: 0.12, ..style::fg(&self.theme) }));
        let spans_of = |spans: &'a [news::Span], size: u32, bold: bool| -> Element<'a, Message> {
            let v: Vec<iced::widget::text::Span<'a, String>> = spans
                .iter()
                .map(|s| {
                    let font = Font {
                        weight: if s.bold || bold { iced::font::Weight::Bold } else { iced::font::Weight::Normal },
                        style: if s.italic { iced::font::Style::Italic } else { iced::font::Style::Normal },
                        family: if s.code { iced::font::Family::Monospace } else { iced::font::Family::SansSerif },
                        ..Font::DEFAULT
                    };
                    let mut sp = iced::widget::span(s.text.as_str()).font(font).strikethrough(s.strike);
                    if s.code {
                        sp = sp.background_maybe(code_bg);
                    }
                    if let Some(url) = &s.link {
                        sp = sp.link(url.clone()).color(accent).underline(true);
                    }
                    sp
                })
                .collect();
            iced::widget::rich_text(v).size(size).on_link_click(Message::OpenNewsLink).into()
        };
        let mut col = column![
            row![
                column![text(p.title.as_str()).size(22).font(BOLD), text(nice_date(&p.date)).size(12).style(style::muted_text)].spacing(4).width(Length::Fill),
                small("Open on clonehero.net", Some(Message::OpenNewsLink(p.url.clone()))),
            ]
            .spacing(12)
            .align_y(Alignment::Start),
        ]
        .spacing(10)
        .padding([4, 8]);
        for b in &p.blocks {
            col = col.push(match b {
                news::Block::Heading(n, s) => {
                    let size = match n {
                        1 => 19,
                        2 => 17,
                        _ => 15,
                    };
                    container(spans_of(s, size, true)).padding(iced::Padding { top: 6.0, ..Default::default() }).into()
                }
                news::Block::Paragraph(s) => spans_of(s, 14, false),
                news::Block::Item(depth, s) => row![
                    space().width(Length::Fixed(14.0 * f32::from(*depth - 1))),
                    text(if *depth > 1 { "◦" } else { "•" }).size(14),
                    spans_of(s, 14, false)
                ]
                .spacing(8)
                .into(),
                news::Block::Rule => iced::widget::rule::horizontal(1).into(),
                news::Block::Note(n) => text(n.as_str()).size(12).style(style::muted_text).into(),
            });
        }
        col.into()
    }

    fn list_row<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let selected = self.page == Page::Install && self.selected.as_deref() == Some(i.key.as_str());
        let mut top = row![text(i.label()).size(14).font(BOLD)]
            .spacing(6)
            .align_y(Alignment::Center);
        if self.is_running(&i.key) {
            top = top.push(text("● running").size(11).style(style::good_text));
        }
        top = top.push(space().width(Length::Fill));
        if self.store.default.as_deref() == Some(i.key.as_str()) {
            top = top.push(text("★").size(12).style(style::accent_text));
        }
        if let Some(c) = &i.channel {
            top = top.push(container(text(c.as_str()).size(11)).padding([1, 6]).style(style::badge));
        }
        // A named install keeps its version in sight under the name.
        let place = match (&i.name, &i.version) {
            (Some(_), Some(v)) => format!("{v} · {}", i.short_dir()),
            _ => i.short_dir(),
        };
        let sub = if i.exists {
            text(place).size(12).style(style::muted_text)
        } else {
            text(format!("Not found: {}", i.short_dir())).size(12).style(style::warn_text)
        };
        button(column![top, sub].spacing(3))
            .width(Length::Fill)
            .padding([8, 10])
            .style(style::list_item(selected))
            .on_press(Message::Select(i.key.clone()))
            .into()
    }

    fn detail<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let k = &i.key;
        let prefs = self.store.installs.get(k);
        let job = self.jobs.get(k);
        let updating = self.updates.get(k).is_some_and(|u| matches!(u.state, releases::Event::Applying(..)));
        let busy = job.is_some_and(Job::busy) || updating;

        let mut facts: Vec<String> = i.name.as_ref().and(i.version.as_ref()).map(|v| format!("Clone Hero {v}")).into_iter().collect();
        facts.extend(i.channel.iter().chain(&i.tag).cloned());
        facts.push(if i.portable { "portable" } else { "normal install" }.into());
        facts.push(if i.official { "from the official launcher" } else { "added by you" }.into());
        let (play_label, press) = self.play_button(i);
        let play = button(text(play_label).size(15).font(BOLD))
            .padding([10, 30])
            .style(button::primary)
            .on_press_maybe(press.filter(|_| i.exists && !busy));
        let quiet = |label: &'static str, m: Message| button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press(m);
        let title: Element<'a, Message> = match &self.renaming {
            Some((rk, name)) if rk == k => row![
                text_input("Name", name)
                    .id(RENAME_ID)
                    .on_input(Message::RenameInput)
                    .on_submit(Message::SaveRename)
                    .size(18)
                    .padding([4, 8])
                    .width(Length::Fixed(280.0)),
                small("Save", Some(Message::SaveRename)),
                quiet("Cancel", Message::CancelRename),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
            _ => row![text(i.title()).size(22).font(BOLD), quiet("Rename", Message::StartRename(k.clone()))].spacing(8).align_y(Alignment::Center).into(),
        };
        let heading = row![
            // The text takes what's left, so a narrow window wraps it instead of squashing Play.
            column![title, text(facts.join(" · ")).size(13).style(style::muted_text)].spacing(4).width(Length::Fill),
            play,
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let folder = row![
            text(i.dir.display().to_string()).size(12).style(style::muted_text),
            space().width(Length::Fill),
            small("Open folder", Some(Message::OpenFolder(i.dir.clone()))),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let ours = prefs.map_or(0, |p| p.playtime);
        let last = [i.official_last_played.as_deref(), prefs.and_then(|p| p.last_played.as_deref())].into_iter().flatten().max();
        let stats = row![
            stat("Played", duration(i.official_playtime + ours)),
            stat("Last played", last.map_or("never".into(), when)),
            stat("Through Truss Launcher", duration(ours)),
        ]
        .spacing(36);

        let options = section(
            "Launch options",
            column![
                text_input("e.g. -screen-fullscreen 0 -screen-width 1920 -screen-height 1080", prefs.map_or("", |p| p.args.as_str()))
                    .on_input(Message::Args)
                    .size(13)
                    .padding([6, 8]),
            ]
            .spacing(6),
        );

        let can_use_files = i.manifest.is_some() && i.exists && !busy;
        let check = section(
            "Game files",
            column![row![small("Check files", can_use_files.then(|| Message::Check(k.clone())))], self.check_view(i, job)].spacing(8),
        );
        let keep = section(
            "Keep this version",
            column![
                row![small("Copy to…", can_use_files.then(|| Message::CopyTo(k.clone())))],
                self.copy_view(job),
            ]
            .spacing(8),
        );

        let is_default = self.store.default.as_deref() == Some(k.as_str());
        let newer = self.newer_than(i).filter(|_| i.exists);
        // The update prompt shows for the default install (any install while none is default),
        // until dismissed for that version; an update already under way always shows.
        let prompt = newer.filter(|n| {
            self.updates.contains_key(k)
                || ((is_default || self.store.default.is_none()) && prefs.and_then(|p| p.dismissed_update.as_ref()) != Some(&n.version))
        });
        let mut footer = row![
            small(if is_default { "Default ★" } else { "Make default" }, (!is_default).then(|| Message::MakeDefault(k.clone()))),
            space().width(Length::Fill),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        // On the default install, a dismissed prompt leaves a quiet button down here; other installs show nothing.
        if let (Some(n), None, true) = (newer, prompt, is_default) {
            footer = footer.push(
                button(text(format!("Update to {}…", n.version)).size(12)).padding([4, 8]).style(style::subtle).on_press(Message::UpdateCheck(k.clone())),
            );
        }
        let footer = footer.push(
            button(text("Remove from list").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::Remove(k.clone())),
        );

        let mut col = column![heading, folder].spacing(18).padding([4, 8]);
        if i.exists && !i.portable {
            col = col.push(section(
                "Normal install",
                column![
                    row![
                        hint("Settings and scores shared with other normal installs."),
                        space().width(Length::Fill),
                        small("Make portable", Some(Message::MakePortable(k.clone()))),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
            ));
        }
        if let Some(newer) = prompt {
            col = col.push(section("Update", self.update_view(i, newer)));
        }
        if !i.exists {
            col = col.push(text(format!("{} isn't in this folder any more.", installs::EXE)).size(13).style(style::warn_text));
        }
        col = col.push(stats).push(options).push(self.songs_view(i));
        // Only on 4080 installs, and not when that's automatic: no empty space otherwise.
        if let Some(sc) = self.song_cache_view(i) {
            col = col.push(sc);
        }
        col = col.push(self.mods_view(i)).push(self.copy_settings_view(i)).push(check).push(keep);
        if !i.backups.is_empty() {
            col = col.push(section("Undo an update", self.backups_view(i)));
        }
        col.push(footer).into()
    }

    /// Saves the window's size and place, and the tab it's on, for next time.
    fn remember_window(&mut self) {
        self.store.window = Some(self.place);
        self.store.page = Some(
            match self.page {
                Page::Install => "installs",
                Page::Versions => "download",
                Page::News => "news",
                Page::Gallery => "gallery",
                Page::Settings => "settings",
            }
            .to_string(),
        );
        self.save();
    }

    /// The install the header's Play button starts.
    fn default_install(&self) -> Option<&Install> {
        self.store.default.as_deref().and_then(|d| self.find(d))
    }

    /// Where an install's song cache is.
    fn cache_path(i: &Install) -> Option<PathBuf> {
        let settings = settings_copy::data_dir(&i.dir, i.portable)?;
        Some(song_cache::data_folder(&i.dir, i.version.as_deref())?.join(song_cache::cache_name(&settings)))
    }

    /// For a 4080 install: the default install's 1.1 cache, the 4080 cache to write, and the
    /// 4080 install's songs folders. `None` when there's nothing to make it from.
    fn song_cache_job(&self, k: &str) -> Option<(PathBuf, PathBuf, Vec<String>)> {
        let i = self.find(k).filter(|i| song_cache::is_4080(i.version.as_deref()))?;
        let d = self.default_install().filter(|d| d.key != i.key && song_cache::is_11(d.version.as_deref()))?;
        let (src, dest) = (Self::cache_path(d)?, Self::cache_path(i)?);
        if !src.is_file() || installs::key(&src) == installs::key(&dest) {
            return None;
        }
        let folders = settings_copy::data_dir(&i.dir, i.portable).map(|s| settings_copy::songs_folders(&s)).unwrap_or_default();
        Some((src, dest, folders))
    }

    /// Gives an install other than the default its own song cache file, if it shares the
    /// default's (same data folder, same file name, settings of its own). Says what it did.
    fn give_own_cache(&self, k: &str) -> Option<String> {
        let i = self.find(k)?;
        let d = self.default_install().filter(|d| d.key != i.key)?;
        let (mine, theirs) = (settings_copy::data_dir(&i.dir, i.portable)?, settings_copy::data_dir(&d.dir, d.portable)?);
        if installs::key(&mine) == installs::key(&theirs) {
            return None; // shared settings: there's only one cache name to have
        }
        let folder = song_cache::data_folder(&i.dir, i.version.as_deref())?;
        let cache_of = |x: &Install| Self::cache_path(x).map(|p| installs::key(&p));
        if cache_of(i) != cache_of(d) {
            return None;
        }
        // Names other installs in the same data folder use.
        let taken: Vec<String> = self
            .installs
            .iter()
            .filter(|o| song_cache::data_folder(&o.dir, o.version.as_deref()).is_some_and(|f| installs::key(&f) == installs::key(&folder)))
            .filter_map(|o| settings_copy::data_dir(&o.dir, o.portable).map(|s| song_cache::cache_name(&s)))
            .collect();
        let name = song_cache::free_name(&folder, &taken);
        match song_cache::set_cache_name(&mine, &name) {
            Ok(()) => Some(format!("{} now keeps its song list in {name}, so it doesn't overwrite {}'s.", i.label(), d.label())),
            Err(_) => None,
        }
    }

    /// What an install's play button says and does: Play, or Close while its game runs.
    fn play_button(&self, i: &Install) -> (&'static str, Option<Message>) {
        if self.cache_jobs.contains_key(&i.key) {
            ("Preparing", None)
        } else if !self.is_running(&i.key) {
            ("Play", self.running.is_none().then(|| Message::Play(i.key.clone())))
        } else if self.closing.is_some_and(|pid| pid == self.pid_of(&i.key)) {
            ("Closing", None)
        } else {
            ("Close", Some(Message::CloseGame(i.key.clone())))
        }
    }

    /// The process id of an install's running game (0 when there's none yet).
    fn pid_of(&self, k: &str) -> u32 {
        if self.running.as_deref() == Some(k) { self.game_pid.load(Ordering::SeqCst) } else { self.open.get(k).copied().unwrap_or(0) }
    }

    /// Starts an install (by key).
    fn launch(&mut self, k: String) -> Task<Message> {
        let Some(i) = self.find(&k).filter(|_| self.running.is_none()) else { return Task::none() };
        let (exe, dir) = (i.exe.clone(), i.dir.clone());
        let mut args = Vec::new();
        let account = self.accounts.active().filter(|_| installs::has_accounts(i.version.as_deref()));
        let signed_in = account.is_some();
        if let Some(s) = account {
            args.push("--lbsToken".to_string());
            args.push(s.game_token().to_string());
        }
        args.extend(installs::split_args(self.store.installs.get(&k).map_or("", |p| p.args.as_str())));
        self.running = Some(k.clone());
        self.status = None;
        let game = Task::perform(play(exe, dir, args, self.game_pid.clone()), move |r| Message::Exited(k, r));
        if !signed_in {
            return game;
        }
        let check = Task::perform(account::game_loaded_account(std::time::SystemTime::now()), Message::GameSignedIn);
        return Task::batch([game, check]);
    }

    /// For 4080 installs: make the song list from the default install's (unless that's automatic).
    fn song_cache_view<'a>(&'a self, i: &'a Install) -> Option<Element<'a, Message>> {
        let k = &i.key;
        // While a song list is being made the bar shows, even when that's automatic.
        if let Some(&(done, total)) = self.cache_jobs.get(k) {
            let pct = if total == 0 { 0.0 } else { done as f32 / total as f32 };
            let label = if total == 0 { "Reading the song list…".to_string() } else { format!("Making the song list… {done} of {total} songs") };
            return Some(section("Song cache", column![text(label).size(13), progress_bar(0.0..=1.0, pct).girth(6)].spacing(8)));
        }
        if self.store.auto_song_cache {
            return None;
        }
        let Some((src, dest, _)) = self.song_cache_job(k) else { return None };
        let state = if song_cache::format(&dest) != Some(song_cache::FORMAT_4080) {
            "Its song list isn't one this version can read, so it rescans your songs when it starts."
        } else if song_cache::out_of_date(&src, &dest) {
            "Your default install's song list has changed since this one was made."
        } else {
            "Up to date with your default install's song list."
        };
        let button = if self.copied_at.get(&format!("cache:{k}")).is_some_and(|t| t.elapsed() < COPIED_FOR) {
            small_owned("Done ✓".into(), None)
        } else {
            small("Convert song cache", (!self.any_running()).then(|| Message::ConvertSongCache(k.clone())))
        };
        Some(section("Song cache", row![column![hint(state)].width(Length::Fill), button].spacing(8).align_y(Alignment::Center)))
    }

    /// FST for this install.
    fn mods_view<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let k = &i.key;
        let catalog = match &self.mods {
            None => return section("Mods", hint("Looking up FST's releases on GitHub…")),
            Some(Err(e)) => {
                return section(
                    "Mods",
                    row![column![hint(format!("Couldn't get FST's releases: {e}"))].width(Length::Fill), small("Try again", Some(Message::LoadMods))].spacing(8).align_y(Alignment::Center),
                );
            }
            Some(Ok(c)) => c,
        };
        let running = self.is_running(k);
        let mini = |label: String, msg: Option<Message>| -> Element<'a, Message> { button(text(label).size(12)).padding([4, 8]).style(style::subtle).on_press_maybe(msg).into() };
        let state = mods::state(&i.dir, Some(catalog));
        let target = catalog.for_game(i.version.as_deref());
        let job = self.mod_jobs.get(k);
        let ok = !running && job.is_none();
        let status: String = match (&state, &target) {
            (mods::State::Missing, Ok(_)) => "Not installed".into(),
            (mods::State::Missing, Err(e)) => e.clone(),
            (mods::State::Installed { on, version }, _) => {
                let v = version.as_ref().map(|v| format!("v{v}")).unwrap_or_else(|| "Installed".into());
                format!("{v} · {}", if *on { "on" } else { "off" })
            }
            (mods::State::Other, _) => format!("Another mod is using {}, so FST can't go here.", mods::DLL),
        };
        let mut buttons = row![].spacing(4).align_y(Alignment::Center);
        if let Some(d) = job {
            let t = match d.state {
                releases::Event::Downloading(done, total) if total > 0 => format!("Downloading… {} of {} KB", done >> 10, total >> 10),
                releases::Event::Checking => "Checking…".into(),
                _ => "Downloading…".into(),
            };
            buttons = buttons.push(text(t).size(12).style(style::muted_text));
        } else {
            match (&state, &target) {
                (mods::State::Missing, Ok(r)) => buttons = buttons.push(small_owned(format!("Install v{}", r.version()), ok.then(|| Message::ModInstall(k.clone())))),
                (mods::State::Installed { on, version }, _) => {
                    if let Ok(r) = &target
                        // Not when it's the same, or newer than any release.
                        && version.as_ref().is_none_or(|v| installs::version_order(&Some(v.clone())) < installs::version_order(&Some(r.version().to_string())))
                    {
                        let label = if version.is_some() { format!("Update to v{}", r.version()) } else { format!("Reinstall v{}", r.version()) };
                        buttons = buttons.push(mini(label, ok.then(|| Message::ModInstall(k.clone()))));
                    }
                    buttons = buttons.push(mini(if *on { "Turn off".into() } else { "Turn on".into() }, ok.then(|| Message::ModOn(k.clone(), !*on))));
                    buttons = buttons.push(mini("Remove".into(), ok.then(|| Message::ModRemove(k.clone()))));
                }
                _ => {}
            }
        }
        buttons = buttons.push(mini("GitHub".into(), Some(Message::ModPage)));
        let mut c = column![row![
            column![row![text(mods::NAME).size(14).font(BOLD), text(status).size(12).style(style::muted_text)].spacing(8).align_y(Alignment::Center)]
                .spacing(2)
                .width(Length::Fill),
            buttons,
        ]
        .spacing(8)
        .align_y(Alignment::Center)]
        .spacing(8);
        if running {
            c = c.push(hint("Close Clone Hero first: FST's file is in use while it runs."));
        }
        section("Mods", c)
    }

    /// The songs folders this install's Clone Hero looks in.
    fn songs_view<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let k = &i.key;
        let Some(data) = settings_copy::data_dir(&i.dir, i.portable) else { return column![].into() };
        let has_settings = data.join("settings.ini").is_file();
        let busy = self.any_running();
        let folders = settings_copy::songs_list(&data);
        let mut c = column![].spacing(6);
        if !has_settings {
            c = c.push(hint("Start this install once so it makes its settings, then pick its songs folders here."));
            return section("Songs folders", c);
        }
        if folders.is_empty() {
            c = c.push(hint("No songs folders yet."));
        }
        for (n, folder) in folders.iter().enumerate() {
            let f = &folder.path;
            let missing = !Path::new(f).is_dir();
            let mut name = text(f.clone()).size(13);
            if missing {
                name = name.style(style::warn_text);
            } else if !folder.on {
                name = name.style(style::muted_text);
            }
            let tick = iced::widget::checkbox(folder.on).size(16);
            let tick = if busy { tick } else { tick.on_toggle({ let k = k.clone(); move |on| Message::ToggleSongsFolder(k.clone(), n, on) }) };
            c = c.push(
                row![
                    tick,
                    name.width(Length::Fill),
                    text(if missing { "not found" } else { "" }).size(12).style(style::warn_text),
                    button(text("Open").size(12)).padding([4, 8]).style(style::subtle).on_press_maybe((!missing).then(|| Message::OpenFolder(PathBuf::from(f)))),
                    button(text("Remove").size(12)).padding([4, 8]).style(style::subtle).on_press_maybe((!busy).then(|| Message::RemoveSongsFolder(k.clone(), n))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let note = if busy {
            "Close Clone Hero first: it saves its settings when it closes."
        } else if i.portable {
            ""
        } else {
            "Shared with other normal installs."
        };
        c = c.push(row![column![hint(note)].width(Length::Fill), small("Add folder…", (!busy).then(|| Message::AddSongsFolder(k.clone())))].spacing(8).align_y(Alignment::Center));
        section("Songs folders", c)
    }

    /// Copy settings from another install into this one.
    fn copy_settings_view<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let k = &i.key;
        let here = settings_copy::data_dir(&i.dir, i.portable);
        let shares = |o: &Install| here.is_some() && settings_copy::data_dir(&o.dir, o.portable).map(|d| installs::key(&d)) == here.as_ref().map(|d| installs::key(d));
        let others: Vec<Pick> = self.installs.iter().filter(|o| o.key != *k && !shares(o)).map(|o| Pick { key: o.key.clone(), label: o.label() }).collect();
        let picked = self.copy_from.get(k).and_then(|f| others.iter().find(|p| &p.key == f)).cloned();
        let mut c = column![].spacing(8);
        if others.is_empty() {
            c = c.push(hint("There's no other install with settings of its own to copy from."));
            return c.into();
        }
        let busy = self.any_running();
        c = c.push(
            row![
                text("From").size(13),
                iced::widget::pick_list(others, picked.clone(), {
                    let k = k.clone();
                    move |p: Pick| Message::CopyFrom(k.clone(), p.key)
                })
                .placeholder("Pick an install")
                .text_size(13)
                .padding([5, 10]),
                iced::widget::checkbox(self.copy_songs).label("Use its songs folders too").on_toggle(Message::CopySongs).size(16).text_size(13),
                space().width(Length::Fill),
                if self.copied_at.get(k).is_some_and(|t| t.elapsed() < COPIED_FOR) {
                    small("Copied ✓", None)
                } else {
                    small("Copy settings", (picked.is_some() && !busy).then(|| Message::CopySettings(k.clone())))
                },
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
        if busy {
            c = c.push(hint("Close Clone Hero first: it saves its settings when it closes."));
        }
        if here.as_deref().and_then(settings_copy::last_backup).is_some() {
            c = c.push(row![
                space().width(Length::Fill),
                button(text("Undo last copy").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::UndoSettingsCopy(k.clone())),
            ].align_y(Alignment::Center));
        }
        section("Copy settings", c)
    }

    fn update_view<'a>(&'a self, i: &'a Install, newer: &'a releases::Release) -> Element<'a, Message> {
        let k = &i.key;
        let to = newer.version.as_str();
        let cancel = || small("Cancel", Some(Message::CancelUpdate(k.clone())));
        match self.updates.get(k).map(|u| &u.state) {
            None | Some(releases::Event::Installed(_) | releases::Event::Updated | releases::Event::Unpacking(..) | releases::Event::RunningInstaller) => {
                let mut c = column![
                    row![
                        text(format!("Clone Hero {to} is out.")).size(13).style(style::accent_text),
                        space().width(Length::Fill),
                        button(text("Dismiss").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::DismissUpdate(k.clone(), to.to_string())),
                        button(text(format!("Update to {to}…")).size(13)).padding([6, 12]).style(button::primary).on_press(Message::UpdateCheck(k.clone())),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    hint(format!("{} MB", newer.asset.as_ref().map_or(0, |a| a.size >> 20))),
                ]
                .spacing(8);
                if i.official {
                    c = c.push(hint("The official launcher also manages this folder and may still show the old version."));
                }
                c.into()
            }
            Some(releases::Event::Downloading(done, total)) => {
                column![progress_mb(format!("Downloading {to}… {} of {} MB", done >> 20, total >> 20), *done, *total), row![cancel()]].spacing(8).into()
            }
            Some(releases::Event::Checking) => column![hint("Checking the download against GitHub's checksum…"), row![cancel()]].spacing(8).into(),
            Some(releases::Event::Comparing(d, t)) => column![progress(format!("Comparing with your files… {d} of {t}"), *d, *t), row![cancel()]].spacing(8).into(),
            Some(releases::Event::Planned(plan)) => self.plan_view(k, plan),
            Some(releases::Event::Applying(d, t)) => progress(format!("Updating… {d} of {t} steps. Don't start the game until it's done."), *d, *t),
            Some(releases::Event::Failed(e)) => column![
                text(e.clone()).size(13).style(style::bad_text),
                row![small("Try again", Some(Message::UpdateCheck(k.clone()))), small("Dismiss", Some(Message::CancelUpdate(k.clone())))].spacing(8),
            ]
            .spacing(8)
            .into(),
        }
    }

    fn plan_view<'a>(&'a self, k: &'a str, plan: &'a update::Plan) -> Element<'a, Message> {
        let from = plan.from.as_deref().unwrap_or("this version");
        if plan.add.is_empty() && plan.replace.is_empty() {
            return column![
                hint(format!("Every game file already matches {}; there's nothing to update.", plan.to)),
                row![small("OK", Some(Message::CancelUpdate(k.to_string())))],
            ]
            .spacing(8)
            .into();
        }
        let mut c = column![
            text(format!(
                "Updating {from} → {}: {} files replaced, {} added, {} already the same ({} MB to write).",
                plan.to,
                plan.replace.len(),
                plan.add.len(),
                plan.same,
                plan.bytes >> 20
            ))
            .size(13),
        ]
        .spacing(4);
        if plan.songs > 0 {
            c = c.push(hint(format!("{} of them are the game's built-in songs.", plan.songs)));
        }
        let names: Vec<String> = plan.replace.iter().map(|p| format!("replace  {p}")).chain(plan.add.iter().map(|p| format!("add      {p}"))).collect();
        for n in names.iter().take(10) {
            c = c.push(text(n.clone()).size(12).font(Font::MONOSPACE).style(style::muted_text));
        }
        if names.len() > 10 {
            c = c.push(hint(format!("and {} more", names.len() - 10)));
        }
        c = c.push(hint(format!("Replaced files are backed up, so you can go back to {from}.")));
        c.push(
            row![
                button(text("Update now").size(13).font(BOLD)).padding([6, 14]).style(button::primary).on_press(Message::ConfirmUpdate(k.to_string())),
                small("Cancel", Some(Message::CancelUpdate(k.to_string()))),
            ]
            .spacing(8),
        )
        .into()
    }

    fn backups_view<'a>(&'a self, i: &'a Install) -> Element<'a, Message> {
        let mut c = column![].spacing(10);
        for b in &i.backups {
            let from = b.from.as_deref().unwrap_or("the earlier version");
            c = c.push(
                column![
                    text(format!("Updated {from} → {} on {}. Kept: {} replaced files ({} MB).", b.to, when(&b.made), b.replaced.len(), b.bytes >> 20)).size(13),
                    row![
                        small("Go back to this", Some(Message::RestoreBackup(b.path.clone()))),
                        button(text("Delete backup").size(12)).padding([4, 8]).style(style::subtle).on_press(Message::DeleteBackup(b.path.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
            );
        }
        c.into()
    }

    fn check_view<'a>(&self, i: &Install, job: Option<&Job>) -> Element<'a, Message> {
        match job {
            Some(Job::Checking(d, t)) => progress(format!("Checking… {d} of {t} files"), *d, *t),
            Some(Job::Checked(r)) if r.all_good() => {
                let v = i.version.as_deref().unwrap_or("version");
                text(format!("All {} game files match the official {v} ✓", r.good)).size(13).style(style::good_text).into()
            }
            Some(Job::Checked(r)) => {
                let mut c = column![
                    text(format!("{} match · {} changed · {} missing", r.good, r.changed.len(), r.missing.len())).size(13).style(style::warn_text)
                ]
                .spacing(3);
                let names = r.missing.iter().map(|p| format!("missing  {p}")).chain(r.changed.iter().map(|p| format!("changed  {p}")));
                let shown: Vec<String> = names.collect();
                for n in shown.iter().take(12) {
                    c = c.push(text(n.clone()).size(12).font(Font::MONOSPACE).style(style::muted_text));
                }
                if shown.len() > 12 {
                    c = c.push(hint(format!("and {} more", shown.len() - 12)));
                }
                c.push(hint("Mods replace some files on purpose. Otherwise, reinstalling this version from the official launcher restores them.")).into()
            }
            Some(Job::Failed { copy: false, message }) => text(message.clone()).size(13).style(style::bad_text).into(),
            _ if i.manifest.is_none() => hint("The official launcher hasn't saved a file list for this version, so its files can't be checked or copied."),
            _ => column![].into(),
        }
    }

    fn copy_view<'a>(&self, job: Option<&Job>) -> Element<'a, Message> {
        match job {
            Some(Job::Copying(d, t)) => progress(format!("Copying… {d} of {t} files"), *d, *t),
            Some(Job::Copied(p)) => text(format!("Copied to {} ✓", p.display())).size(13).style(style::good_text).into(),
            Some(Job::Failed { copy: true, message }) => text(message.clone()).size(13).style(style::bad_text).into(),
            _ => space().height(0).into(),
        }
    }
}

async fn play(exe: PathBuf, dir: PathBuf, args: Vec<String>, pid: Arc<AtomicU32>) -> Result<u64, String> {
    let start = std::time::Instant::now();
    let mut child = tokio::process::Command::new(&exe)
        .current_dir(&dir)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Couldn't start Clone Hero: {e}"))?;
    pid.store(child.id().unwrap_or(0), Ordering::SeqCst);
    let ended = child.wait().await;
    pid.store(0, Ordering::SeqCst);
    ended.map_err(|e| format!("Lost track of Clone Hero: {e}"))?;
    Ok(start.elapsed().as_secs())
}

#[derive(Debug, Clone)]
enum CacheEvent {
    /// Songs done of how many.
    Progress(usize, usize),
    Done(Result<String, String>),
}

/// "2026-12-10" → "10 Dec 2026".
fn nice_date(d: &str) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|x| x.format("%-d %b %Y").to_string()).unwrap_or_else(|_| d.to_string())
}

/// Settings > Credits: what Truss Launcher builds on, uses, or is made with.
fn credits_view() -> Element<'static, Message> {
    let link = |name: &'static str, url: &'static str| {
        button(text(format!("{name} ↗")).size(13).wrapping(iced::widget::text::Wrapping::None))
            .padding(0)
            .style(|t: &Theme, st| button::Style {
                background: None,
                text_color: if matches!(st, button::Status::Hovered | button::Status::Pressed) { style::fg(t) } else { style::accent(t) },
                ..Default::default()
            })
            .on_press(Message::OpenCredit(url))
    };
    let entry = |name: &'static str, url: &'static str, what: &'static str| -> Element<'static, Message> {
        column![link(name, url), text(what).size(12).style(style::muted_text)].spacing(1).into()
    };
    let heading = |s: &'static str| -> Element<'static, Message> {
        container(text(s).size(12).font(BOLD)).padding(iced::Padding { top: 6.0, ..Default::default() }).into()
    };
    let libraries: &[(&str, &str)] = &[
        ("iced", "https://github.com/iced-rs/iced"),
        ("tokio", "https://github.com/tokio-rs/tokio"),
        ("futures", "https://github.com/rust-lang/futures-rs"),
        ("reqwest", "https://github.com/seanmonstar/reqwest"),
        ("rustls", "https://github.com/rustls/rustls"),
        ("serde", "https://github.com/serde-rs/serde"),
        ("serde_json", "https://github.com/serde-rs/json"),
        ("BLAKE3", "https://github.com/BLAKE3-team/BLAKE3"),
        ("RustCrypto hashes", "https://github.com/RustCrypto/hashes"),
        ("crc32fast", "https://github.com/srijs/rust-crc32fast"),
        ("base64", "https://github.com/marshallpierce/rust-base64"),
        ("zip", "https://github.com/zip-rs/zip2"),
        ("sevenz-rust2", "https://github.com/hasenbanck/sevenz-rust"),
        ("unrar", "https://github.com/muja/unrar.rs"),
        ("zstd", "https://github.com/gyscos/zstd-rs"),
        ("image", "https://github.com/image-rs/image"),
        ("rfd", "https://github.com/PolyMeilex/rfd"),
        ("open", "https://github.com/Byron/open-rs"),
        ("directories", "https://github.com/soc/directories-rs"),
        ("chrono", "https://github.com/chronotope/chrono"),
        ("windows-rs", "https://github.com/microsoft/windows-rs"),
        ("windows-dpapi", "https://github.com/sheridans/windows-dpapi"),
    ];
    let libs = libraries.iter().fold(row![].spacing(12), |r, (n, u)| r.push(link(n, u))).wrap().vertical_spacing(6);

    column![
        heading("Clone Hero"),
        entry(
            "Clone Hero",
            "https://clonehero.net",
            "by srylain and the Clone Hero team. The game itself, its GitHub releases, its official file lists and installers, and its sign-in. Truss Launcher is unofficial and not affiliated with Clone Hero.",
        ),
        entry("Clone Hero releases", "https://github.com/clonehero-game/releases", "Every version on the Download tab, with its notes and checksums."),
        heading("Mods"),
        entry(
            "Faster Scanning Thing",
            "https://github.com/graindead/faster-scanning-thing",
            "FST, the scan speed-up and F9 rescan mod installed from an install's page.",
        ),
        heading("From Truss"),
        entry("Truss", "https://github.com/graindead/truss", "The themes, the title bar and the icon's style."),
        heading("Built with"),
        libs,
        text("Each library under its own licence; .rar releases are opened with RARLAB's UnRAR, through unrar.").size(12).style(style::muted_text),
    ]
    .spacing(8)
    .into()
}

/// Makes a 4080 song cache from a 1.1 one, off the UI thread, saying how far it's got.
fn convert_song_cache(src: PathBuf, dest: PathBuf, folders: Vec<String>) -> impl futures::Stream<Item = CacheEvent> {
    iced::stream::channel(16, async move |mut tx: futures::channel::mpsc::Sender<CacheEvent>| {
        use futures::SinkExt;
        let progress = tx.clone();
        let result = tokio::task::spawn_blocking(move || {
            song_cache::convert_file(&src, &dest, &folders, &|done, total| {
                let _ = progress.clone().try_send(CacheEvent::Progress(done, total));
            })
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r)
        .map(|done| {
            let left = match done.left_out {
                0 => String::new(),
                n => format!(" ({n} left out: .sng songs, 1.1's built-in songs and songs outside this version's folders)"),
            };
            format!("Song list made with {} songs{left} ✓ The old one is kept as a .bak.", done.songs)
        });
        let _ = tx.send(CacheEvent::Done(result)).await;
    })
}

async fn pick_folder(title: &'static str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new().set_title(title).pick_folder().await.map(|h| h.path().to_path_buf())
}

/// The Settings preview of the app icon in a theme's colours.
fn icon_handle(theme: &Theme) -> Option<iced::widget::image::Handle> {
    let (rgba, w, h) = app_icon_rgba(theme)?;
    Some(iced::widget::image::Handle::from_rgba(w, h, rgba))
}

/// A theme to pick: its background with its text and accent colours, and its name.
fn theme_swatch<'a>(t: Theme, current: &str) -> Element<'a, Message> {
    let p = t.palette();
    let name = t.to_string();
    let chosen = name == current;
    let dot = |c: iced::Color| container(space().width(10).height(10)).style(move |_: &Theme| container::Style {
        background: Some(c.into()),
        border: iced::Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    });
    let face = container(
        row![dot(p.primary), dot(p.text), text(name.clone()).size(12).color(p.text).wrapping(iced::widget::text::Wrapping::None)].spacing(6).align_y(Alignment::Center),
    )
    .padding([6, 10])
    .width(172)
    .clip(true)
    .style(move |_: &Theme| container::Style {
        background: Some(p.background.into()),
        border: iced::Border { color: if chosen { p.primary } else { iced::Color { a: 0.25, ..p.text } }, width: if chosen { 2.0 } else { 1.0 }, radius: 6.0.into() },
        ..Default::default()
    });
    button(face).padding(0).style(button::text).on_press(Message::ThemePicked(name)).into()
}

/// Windows' own icon font (Windows 10 and 11), as the title bar's buttons use.
const ICONS: Font = Font::with_name("Segoe MDL2 Assets");

fn icon(glyph: char, size: u32) -> iced::widget::Text<'static> {
    text(glyph.to_string()).font(ICONS).size(size)
}

fn small<'a>(label: &'a str, on_press: Option<Message>) -> Element<'a, Message> {
    button(text(label).size(13)).padding([6, 12]).style(style::secondary).on_press_maybe(on_press).into()
}

fn small_owned<'a>(label: String, on_press: Option<Message>) -> Element<'a, Message> {
    button(text(label).size(13)).padding([6, 12]).style(style::secondary).on_press_maybe(on_press).into()
}

fn hint<'a>(s: impl Into<String>) -> Element<'a, Message> {
    text(s.into()).size(12).style(style::muted_text).into()
}

fn stat<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    column![text(label).size(12).style(style::muted_text), text(value).size(17).font(BOLD)].spacing(2).into()
}

/// A page's scrolling area: a slim scroll bar kept clear of the content, so nothing touches it.
/// The list down the left of Installs and News: a heading and a scrolling list in a panel. The
/// scrollbar has its own lane, so it never covers a row's edge, and the list stops inside the
/// panel's border instead of drawing over it.
fn sidebar<'a>(head: Element<'a, Message>, list: Element<'a, Message>) -> Element<'a, Message> {
    use iced::widget::scrollable::{Direction, Scrollbar};
    let list = scrollable(list).direction(Direction::Vertical(Scrollbar::new().width(6).scroller_width(6).spacing(2))).height(Length::Fill);
    container(column![head, list].spacing(4)).padding(iced::Padding { top: 0.0, right: 2.0, bottom: 4.0, left: 0.0 }).width(280).height(Length::Fill).style(style::panel).into()
}

fn pane<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    use iced::widget::scrollable::{Direction, Scrollbar};
    scrollable(container(content).padding(iced::Padding { bottom: 8.0, ..Default::default() }))
        .direction(Direction::Vertical(Scrollbar::new().width(6).scroller_width(6).spacing(12)))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn section<'a>(title: &'a str, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(column![text(title).size(13).font(BOLD), content.into()].spacing(8)).padding([12, 14]).width(Length::Fill).style(style::panel).into()
}

fn progress<'a>(label: String, done: usize, total: usize) -> Element<'a, Message> {
    column![text(label).size(12).style(style::muted_text), progress_bar(0.0..=total.max(1) as f32, done as f32).girth(6)].spacing(6).into()
}

fn progress_mb<'a>(label: String, done: u64, total: u64) -> Element<'a, Message> {
    column![text(label).size(12).style(style::muted_text), progress_bar(0.0..=total.max(1) as f32, done as f32).girth(6)].spacing(6).into()
}

fn duration(secs: u64) -> String {
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    match (h, m, secs) {
        (0, 0, 0) => "not yet".into(),
        (0, 0, _) => "under a minute".into(),
        (0, m, _) => format!("{m}m"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// "2026-12-10T10:40:10.702968" → "10 Dec 2026, 10:40".
fn when(iso: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(iso.get(..19).unwrap_or(iso), "%Y-%m-%dT%H:%M:%S")
        .map(|d| d.format("%-d %b %Y, %H:%M").to_string())
        .unwrap_or_else(|_| iso.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(0), "not yet");
        assert_eq!(duration(30), "under a minute");
        assert_eq!(duration(52851), "14h 40m");
        assert_eq!(when("2026-12-10T10:40:10.702968"), "10 Dec 2026, 10:40");
    }
}
