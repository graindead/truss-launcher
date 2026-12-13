//! Truss's look: quiet styling with hairline dividers, muted secondary text and the accent colour
//! kept for what you act on. The colours come from the chosen theme (themes.rs).

use iced::widget::{button, container, text};
use iced::{Background, Border, Color, Theme};

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1.0 }
}

pub fn bg(t: &Theme) -> Color {
    t.extended_palette().background.base.color
}

pub fn fg(t: &Theme) -> Color {
    t.extended_palette().background.base.text
}

pub fn muted(t: &Theme) -> Color {
    mix(bg(t), fg(t), 0.55)
}

pub fn hairline(t: &Theme) -> Color {
    mix(bg(t), fg(t), 0.11)
}

pub fn raised(t: &Theme) -> Color {
    mix(bg(t), fg(t), 0.035)
}

pub fn accent(t: &Theme) -> Color {
    t.extended_palette().primary.base.color
}

pub fn muted_text(t: &Theme) -> text::Style {
    text::Style { color: Some(muted(t)) }
}

pub fn good_text(t: &Theme) -> text::Style {
    text::Style { color: Some(t.palette().success) }
}

pub fn warn_text(t: &Theme) -> text::Style {
    text::Style { color: Some(t.palette().warning) }
}

pub fn bad_text(t: &Theme) -> text::Style {
    text::Style { color: Some(t.palette().danger) }
}

pub fn accent_text(t: &Theme) -> text::Style {
    text::Style { color: Some(accent(t)) }
}

/// An outlined button that fills in slightly on hover.
pub fn secondary(t: &Theme, s: button::Status) -> button::Style {
    let hover = matches!(s, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hover { raised(t) } else { bg(t) })),
        text_color: if s == button::Status::Disabled { muted(t) } else { fg(t) },
        border: Border { color: hairline(t), width: 1.0, radius: 6.0.into() },
        ..Default::default()
    }
}

/// One option of a choice: outlined in the accent when it's the one chosen.
pub fn choice(chosen: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, s| {
        let hover = matches!(s, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if chosen { mix(bg(t), accent(t), 0.14) } else if hover { raised(t) } else { bg(t) })),
            text_color: if chosen { accent(t) } else { fg(t) },
            border: Border { color: if chosen { accent(t) } else { hairline(t) }, width: 1.0, radius: 6.0.into() },
            ..Default::default()
        }
    }
}

/// Plain muted text that brightens on hover.
pub fn subtle(t: &Theme, s: button::Status) -> button::Style {
    let hover = matches!(s, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hover.then(|| Background::Color(raised(t))),
        text_color: if hover { fg(t) } else { muted(t) },
        border: Border::default().rounded(4),
        ..Default::default()
    }
}

/// A row of the install list: tinted with the accent when selected.
pub fn list_item(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, s| {
        let hover = matches!(s, button::Status::Hovered | button::Status::Pressed);
        let background = if selected {
            mix(bg(t), accent(t), 0.16)
        } else if hover {
            raised(t)
        } else {
            bg(t)
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: fg(t),
            border: Border { color: if selected { mix(bg(t), accent(t), 0.5) } else { Color::TRANSPARENT }, width: 1.0, radius: 6.0.into() },
            ..Default::default()
        }
    }
}

/// A hairline-outlined panel on the page background.
pub fn panel(t: &Theme) -> container::Style {
    container::Style { border: Border { color: hairline(t), width: 1.0, radius: 8.0.into() }, ..Default::default() }
}

/// A small outlined tag ("stable", "default").
pub fn badge(t: &Theme) -> container::Style {
    container::Style {
        text_color: Some(muted(t)),
        border: Border { color: hairline(t), width: 1.0, radius: 4.0.into() },
        ..Default::default()
    }
}

/// A page tab's text: muted until it's the current one or the pointer is on it.
pub fn nav_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, s| button::Style {
        background: None,
        text_color: if active || matches!(s, button::Status::Hovered) { fg(t) } else { muted(t) },
        ..Default::default()
    }
}

/// A page tab, as in Truss: text that brightens on hover, with an accent underline under the
/// current one.
pub fn tab<'a, M: Clone + 'a>(label: &'static str, active: bool, size: u32, msg: M) -> iced::Element<'a, M> {
    iced::widget::column![
        button(iced::widget::text(label).size(size)).padding([6, 4]).style(nav_button(active)).on_press(msg),
        container(iced::widget::space()).height(2).width(iced::Length::Fill).style(move |t: &Theme| container::Style {
            background: active.then(|| accent(t).into()),
            ..Default::default()
        }),
    ]
    .width(iced::Length::Shrink)
    .into()
}

/// Tooltips: a raised surface with a hairline outline, as in Truss.
pub fn popup(t: &Theme) -> container::Style {
    container::Style {
        background: Some(raised(t).into()),
        text_color: Some(fg(t)),
        border: Border { color: hairline(t), width: 1.0, radius: 4.0.into() },
        ..Default::default()
    }
}

/// A window over the page (Manage Accounts): raised, outlined and rounded.
pub fn dialog(t: &Theme) -> container::Style {
    container::Style {
        background: Some(raised(t).into()),
        text_color: Some(fg(t)),
        border: Border { color: hairline(t), width: 1.0, radius: 10.0.into() },
        ..Default::default()
    }
}
