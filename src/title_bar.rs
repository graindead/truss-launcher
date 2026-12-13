//! Truss Launcher's own title bar, the same as Truss's. Windows' title bar is hidden so this one
//! can be drawn in the theme's colours, with the page tabs in it. Drag it to move the window,
//! double-click it to maximize.

use iced::widget::{button, column, container, image, mouse_area, row, space, stack, text};
use iced::{Background, Color, Element, Font, Length, Task, Theme, window};

/// Height of the bar, in logical pixels (room for the page tabs, which sit in it).
const HEIGHT: f32 = 40.0;
/// Windows' own icon font (Windows 10 and 11), for the caption button glyphs.
const GLYPHS: Font = Font::with_name("Segoe MDL2 Assets");

#[derive(Debug, Clone)]
pub enum Msg {
    Drag,
    Minimize,
    ToggleMaximize,
    Close,
    /// Resizing from an edge or corner (Windows' own resize borders go with its title bar).
    Resize(window::Direction),
    /// The window's maximized state, read back after a resize.
    Maximized(bool),
}

pub struct TitleBar {
    maximized: bool,
    /// The app icon in the theme's colours.
    icon: Option<image::Handle>,
}

impl TitleBar {
    pub fn new(icon_rgba: Option<(Vec<u8>, u32, u32)>) -> Self {
        let mut t = TitleBar { maximized: false, icon: None };
        t.set_icon(icon_rgba);
        t
    }

    pub fn set_icon(&mut self, icon_rgba: Option<(Vec<u8>, u32, u32)>) {
        self.icon = icon_rgba.map(|(px, w, h)| image::Handle::from_rgba(w, h, px));
    }

    pub fn update<T: Send + 'static>(&mut self, msg: Msg) -> Task<T> {
        let on_window = |f: fn(window::Id) -> Task<T>| window::oldest().and_then(f);
        match msg {
            Msg::Drag => on_window(window::drag),
            Msg::Minimize => on_window(|id| window::minimize(id, true)),
            Msg::ToggleMaximize => on_window(window::toggle_maximize),
            Msg::Close => on_window(window::close),
            Msg::Resize(d) => window::oldest().and_then(move |id| window::drag_resize(id, d)),
            Msg::Maximized(m) => {
                self.maximized = m;
                Task::none()
            }
        }
    }

    /// Reads whether the window is maximized (after it's resized), for the restore glyph.
    pub fn check_maximized() -> Task<Msg> {
        window::oldest().and_then(window::is_maximized).map(Msg::Maximized)
    }

    /// The bar, with the app's page tabs (`tabs`) after the icon, as in Truss, and `actions`
    /// before the window buttons.
    pub fn view<'a, M: 'a>(&'a self, tabs: Element<'a, M>, actions: Element<'a, M>, wrap: fn(Msg) -> M) -> Element<'a, M> {
        // The icon and the empty part of the bar are what move the window.
        let drag = |e: Element<'a, Msg>| -> Element<'a, M> {
            Element::from(mouse_area(e).on_press(Msg::Drag).on_double_click(Msg::ToggleMaximize)).map(wrap)
        };
        let icon: Element<'a, Msg> = match &self.icon {
            Some(icon) => container(image(icon.clone()).width(16).height(16)).padding([0, 14]).center_y(Length::Fill).into(),
            None => space().width(14).into(),
        };
        let gap: Element<'a, Msg> = container(space()).width(Length::Fill).height(Length::Fill).into();

        // Segoe MDL2 glyphs: ChromeMinimize, ChromeMaximize / ChromeRestore, ChromeClose.
        let max_glyph = if self.maximized { '\u{E923}' } else { '\u{E922}' };
        let captions: Element<'a, Msg> = row![
            caption('\u{E921}', Msg::Minimize, false),
            caption(max_glyph, Msg::ToggleMaximize, false),
            caption('\u{E8BB}', Msg::Close, true),
        ]
        .into();
        let actions = container(actions).center_y(Length::Fill).padding([0, 10]);
        row![drag(icon), tabs, drag(gap), actions, captions.map(wrap)].height(HEIGHT).into()
    }
}

impl TitleBar {
    /// `content` with thin invisible strips along the window's edges and corners that resize
    /// it (none while maximized).
    pub fn frame<'a, M: 'a>(&self, content: Element<'a, M>, wrap: fn(Msg) -> M) -> Element<'a, M> {
        // Always a stack, so maximizing doesn't change the layout's shape (which would reset
        // the page's scroll positions).
        if self.maximized {
            return stack![content, space().width(0).height(0)].into();
        }
        use iced::mouse::Interaction as I;
        use window::Direction as D;
        const EDGE: f32 = 5.0;
        const CORNER: f32 = 10.0;
        let grip = |d: D, cursor: I, w: Length, h: Length| -> Element<'a, Msg> {
            mouse_area(container(space()).width(w).height(h)).on_press(Msg::Resize(d)).interaction(cursor).into()
        };
        let (fill, edge, corner) = (Length::Fill, Length::Fixed(EDGE), Length::Fixed(CORNER));
        let strip = |a: (D, I), mid: (D, I), b: (D, I)| {
            row![grip(a.0, a.1, corner, edge), grip(mid.0, mid.1, fill, edge), grip(b.0, b.1, corner, edge)]
        };
        let edges: Element<'a, Msg> = column![
            strip((D::NorthWest, I::ResizingDiagonallyDown), (D::North, I::ResizingVertically), (D::NorthEast, I::ResizingDiagonallyUp)),
            row![
                grip(D::West, I::ResizingHorizontally, edge, fill),
                space().width(fill),
                grip(D::East, I::ResizingHorizontally, edge, fill)
            ]
            .height(fill),
            strip((D::SouthWest, I::ResizingDiagonallyUp), (D::South, I::ResizingVertically), (D::SouthEast, I::ResizingDiagonallyDown)),
        ]
        .into();
        stack![content, edges.map(wrap)].into()
    }
}

fn muted(t: &Theme) -> Color {
    let c = t.palette().text;
    Color { a: 0.7, ..c }
}

/// One of the minimize / maximize / close buttons: 46 wide like Windows' own, red when the
/// pointer is on close.
fn caption(glyph: char, msg: Msg, close: bool) -> Element<'static, Msg> {
    button(container(text(glyph.to_string()).font(GLYPHS).size(10)).center(Length::Fill))
        .width(46)
        .height(HEIGHT)
        .padding(0)
        .on_press(msg)
        .style(move |t: &Theme, status| {
            let p = t.palette();
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, fg) = match (hovered, close) {
                (true, true) => (Some(Color::from_rgb8(0xc4, 0x2b, 0x1c)), Color::WHITE),
                (true, false) => (Some(Color { a: 0.08, ..p.text }), p.text),
                (false, _) => (None, muted(t)),
            };
            button::Style { background: bg.map(Background::Color), text_color: fg, ..button::Style::default() }
        })
        .into()
}
