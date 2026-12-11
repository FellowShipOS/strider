//! The session's theme applied to Files: the shared theme's dark colours,
//! read again whenever the theme changes, so Files follows a switch live.

use fellowship_theme::{Colours, Rgb};
use iced::widget::{button, container, text, text_input};
use iced::{Background, Border, Color, Shadow, Theme, theme::Palette};

pub fn colours() -> Colours {
    fellowship_theme::colours()
}

pub fn c(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb.0, rgb.1, rgb.2)
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t)
}

pub fn theme() -> Theme {
    let p = colours();
    Theme::custom(
        fellowship_theme::current().0.name.clone(),
        Palette { background: c(p.bg), text: c(p.text), primary: c(p.accent), success: c(p.good), warning: c(p.warning), danger: c(p.bad) },
    )
}

fn flat(text_color: Color) -> button::Style {
    button::Style { background: None, text_color, border: Border { radius: 6.0.into(), ..Default::default() }, shadow: Shadow::default(), snap: true }
}

/// Menu bar titles and toolbar buttons: flat until hovered or open.
pub fn bar_button(open: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let p = colours();
        let mut s = flat(c(p.text));
        if open {
            s.background = Some(Background::Color(mix(c(p.raised), c(p.accent), 0.25)));
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            s.background = Some(Background::Color(c(p.raised)));
        } else if matches!(status, button::Status::Disabled) {
            s.text_color = c(p.muted);
        }
        s
    }
}

pub fn chrome(_: &Theme) -> container::Style {
    let p = colours();
    container::Style { background: Some(Background::Color(c(p.surface))), text_color: Some(c(p.text)), ..Default::default() }
}

pub fn view_area(_: &Theme) -> container::Style {
    let p = colours();
    container::Style { background: Some(Background::Color(c(p.bg))), text_color: Some(c(p.text)), ..Default::default() }
}

pub fn rule(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(c(colours().border))), ..Default::default() }
}

pub fn menu(_: &Theme) -> container::Style {
    let p = colours();
    container::Style {
        background: Some(Background::Color(c(p.surface))),
        text_color: Some(c(p.text)),
        border: Border { color: c(p.border), width: 1.0, radius: 8.0.into() },
        shadow: Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.45), offset: [0.0, 6.0].into(), blur_radius: 16.0 },
        ..Default::default()
    }
}

pub fn menu_item(enabled: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    menu_item_active(enabled, false)
}

pub fn menu_item_active(enabled: bool, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let p = colours();
        let mut s = flat(if enabled { c(p.text) } else { c(p.muted) });
        if enabled && (active || matches!(status, button::Status::Hovered | button::Status::Pressed)) {
            s.background = Some(Background::Color(mix(c(p.raised), c(p.accent), 0.3)));
        }
        s
    }
}

pub fn muted(_: &Theme) -> text::Style {
    text::Style { color: Some(c(colours().muted)) }
}

pub fn heading(_: &Theme) -> text::Style {
    text::Style { color: Some(c(colours().accent)) }
}

/// A path-bar button; the folder you're in is gold-edged.
pub fn crumb(current: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let p = colours();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if current { mix(c(p.raised), c(p.accent), 0.22) } else if hovered { c(p.raised) } else { c(p.surface) })),
            text_color: c(p.text),
            border: Border { color: if current { c(p.accent) } else { c(p.border) }, width: 1.0, radius: 6.0.into() },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn location_input(_: &Theme, _: text_input::Status) -> text_input::Style {
    let p = colours();
    text_input::Style {
        background: Background::Color(c(p.bg)),
        border: Border { color: c(p.accent), width: 1.0, radius: 6.0.into() },
        icon: c(p.muted),
        placeholder: c(p.muted),
        value: c(p.text),
        selection: Color { a: 0.4, ..c(p.accent) },
    }
}

/// A field that doesn't apply.
pub fn input_off(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let p = colours();
    let faint = mix(c(p.muted), c(p.surface), 0.35);
    text_input::Style {
        background: Background::Color(c(p.surface)),
        border: Border { color: mix(c(p.muted), c(p.surface), 0.7), width: 1.0, radius: 6.0.into() },
        placeholder: faint,
        value: faint,
        ..location_input(theme, status)
    }
}

/// An item in the view: tinted when selected.
pub fn item(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = colours();
        container::Style {
            background: selected.then(|| Background::Color(mix(c(p.bg), c(p.accent), 0.28))),
            border: Border { color: if selected { Color { a: 0.8, ..c(p.accent) } } else { Color::TRANSPARENT }, width: 1.0, radius: 6.0.into() },
            ..Default::default()
        }
    }
}

/// A list row: stripes, and the selection across the whole row.
pub fn row(index: usize, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = colours();
        let bg = if selected {
            mix(c(p.bg), c(p.accent), 0.3)
        } else if index % 2 == 1 {
            mix(c(p.bg), c(p.surface), 0.55)
        } else {
            c(p.bg)
        };
        container::Style { background: Some(Background::Color(bg)), ..Default::default() }
    }
}

pub fn place(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let p = colours();
        let mut s = flat(c(p.text));
        if selected {
            s.background = Some(Background::Color(mix(c(p.surface), c(p.accent), 0.22)));
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            s.background = Some(Background::Color(c(p.raised)));
        } else if matches!(status, button::Status::Disabled) {
            s.text_color = c(p.muted);
        }
        s
    }
}

pub fn status_bar(_: &Theme) -> container::Style {
    let p = colours();
    container::Style {
        background: Some(Background::Color(c(p.surface))),
        text_color: Some(c(p.muted)),
        border: Border { color: c(p.border), width: 0.0, radius: 0.0.into() },
        ..Default::default()
    }
}

/// The dimmed window behind a dialog.
pub fn scrim(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.45))), ..Default::default() }
}

pub fn tab(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = colours();
        container::Style {
            background: on.then(|| Background::Color(mix(c(p.raised), c(p.accent), 0.2))),
            border: Border { color: if on { c(p.accent) } else { c(p.border) }, width: 1.0, radius: 6.0.into() },
            ..Default::default()
        }
    }
}

/// A folder a drop would land in.
pub fn drop_target(_: &Theme) -> container::Style {
    let p = colours();
    container::Style {
        background: Some(Background::Color(mix(c(p.bg), c(p.accent), 0.4))),
        border: Border { color: c(p.accent), width: 2.0, radius: 6.0.into() },
        ..Default::default()
    }
}

/// An item currently lifted in a drag-and-drop operation.
pub fn dragging_item(_: &Theme) -> container::Style {
    let p = colours();
    container::Style {
        background: Some(Background::Color(Color { a: 0.25, ..c(p.surface) })),
        border: Border { color: Color { a: 0.35, ..c(p.accent) }, width: 1.0, radius: 6.0.into() },
        text_color: Some(c(p.muted)),
        ..Default::default()
    }
}

/// A list row currently lifted in a drag-and-drop operation.
pub fn dragging_row(_: &Theme) -> container::Style {
    let p = colours();
    container::Style {
        background: Some(Background::Color(Color { a: 0.25, ..c(p.surface) })),
        text_color: Some(c(p.muted)),
        ..Default::default()
    }
}
