//! Design tokens, widget styles and vector icons for the reader chrome.
//!
//! Every visual decision funnels through a [`Skin`], which is the palette resolved for the
//! current theme plus the handful of accent variants the chrome uses. Widgets take a `Copy`
//! skin, so style closures stay cheap and do not borrow the app state.

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::widget::{button, container};
use iced::{
    Background, Border, Color, Element, Length, Point, Rectangle, Shadow, Size, Theme, Vector,
    theme::Palette,
};

use crate::Message;

/// Resolved colours for one theme.
#[derive(Debug, Clone, Copy)]
pub struct Skin {
    /// Window background behind the content columns.
    pub app: Color,
    /// Title bar / command bar / status bar surface.
    pub chrome: Color,
    /// Tool rail surface.
    pub rail: Color,
    /// Canvas behind the document page.
    pub canvas: Color,
    /// Cards, panels and floating surfaces.
    pub surface: Color,
    /// Low-contrast fills for chips, inputs and control groups.
    pub surface_alt: Color,
    pub border: Color,
    pub border_soft: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_soft: Color,
    pub on_accent: Color,
    pub success: Color,
    /// Hover wash for ghost buttons.
    pub hover: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::from_rgb(
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
    )
}

impl Skin {
    /// Resolve the palette for the light or dark theme.
    pub const fn new(dark: bool) -> Self {
        if dark {
            Self {
                app: rgb(0x13161A),
                chrome: rgb(0x13161A),
                rail: rgb(0x13161A),
                canvas: rgb(0x0B0D10),
                surface: rgb(0x171A1F),
                surface_alt: rgb(0x1F242C),
                border: rgb(0x2B3038),
                border_soft: rgb(0x232830),
                text: rgb(0xE9ECF1),
                text_muted: rgb(0x9AA4B2),
                text_faint: rgb(0x6B7480),
                accent: rgb(0x6E8BFF),
                accent_hover: rgb(0x8AA0FF),
                accent_soft: rgb(0x232C48),
                on_accent: rgb(0x0E1013),
                success: rgb(0x4FB07B),
                hover: rgb(0x22272F),
            }
        } else {
            Self {
                app: rgb(0xFFFFFF),
                chrome: rgb(0xFBFBFC),
                rail: rgb(0xF7F8FA),
                canvas: rgb(0xECEEF2),
                surface: rgb(0xFFFFFF),
                surface_alt: rgb(0xF4F6F9),
                border: rgb(0xE4E7ED),
                border_soft: rgb(0xEDEFF3),
                text: rgb(0x14171C),
                text_muted: rgb(0x5A6372),
                text_faint: rgb(0x8B94A3),
                accent: rgb(0x3B5BDB),
                accent_hover: rgb(0x2C46B8),
                accent_soft: rgb(0xEEF1FC),
                on_accent: rgb(0xFFFFFF),
                success: rgb(0x1F7A4D),
                hover: rgb(0xF1F3F7),
            }
        }
    }

    /// Palette handed to iced so default widgets (inputs, scrollbars, menus) follow the theme.
    pub const fn palette(self) -> Palette {
        Palette {
            background: self.app,
            text: self.text,
            primary: self.accent,
            success: self.success,
            warning: rgb(0xB77E33),
            danger: rgb(0xC3423F),
        }
    }
}

/// Build the iced theme for the requested appearance.
pub fn theme(dark: bool) -> Theme {
    let name = if dark { "ofdbox-dark" } else { "ofdbox-light" };
    Theme::custom(name.to_owned(), Skin::new(dark).palette())
}

/// Fill used for the window chrome (title bar, command bar, status bar).
pub fn chrome(skin: Skin) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(skin.chrome.into()),
        ..container::Style::default()
    }
}

/// Opaque surface used by the tool rail and the side panel.
pub fn surface(skin: Skin, color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(color.into()),
        ..container::Style::default()
    }
}

/// Solid hairline used as a separator between the chrome rows.
pub fn hairline(skin: Skin) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(skin.border.into()),
        ..container::Style::default()
    }
}

/// Inset control group (page navigation, zoom controls).
pub fn group(skin: Skin) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface.into()),
        border: Border {
            color: skin.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    }
}

/// Page thumbnail card: white paper with a hairline that turns accent when selected.
pub fn thumbnail_card(skin: Skin, active: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface.into()),
        border: Border {
            color: if active { skin.accent } else { skin.border },
            width: if active { 2.0 } else { 1.0 },
            radius: 6.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.02, 0.04, 0.09, 0.10),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 6.0,
        },
        ..container::Style::default()
    }
}

/// Floating surface (bottom page pill, selection card) with a soft drop shadow.
pub fn floating(skin: Skin, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface.into()),
        border: Border {
            color: skin.border,
            width: 1.0,
            radius: radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.02, 0.04, 0.09, 0.22),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..container::Style::default()
    }
}

/// Dialog card shown above the scrim.
pub fn dialog(skin: Skin) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(skin.text),
        background: Some(skin.surface.into()),
        border: Border {
            color: skin.border,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.02, 0.04, 0.09, 0.35),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 48.0,
        },
        ..container::Style::default()
    }
}

/// Full-window scrim behind modal dialogs.
pub fn scrim(_skin: Skin) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.04, 0.07, 0.12, 0.45))),
        ..container::Style::default()
    }
}

fn filled(skin: Skin, color: Color) -> button::Style {
    button::Style {
        background: Some(color.into()),
        text_color: skin.on_accent,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Primary call-to-action button.
pub fn primary_button(skin: Skin) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let color = match status {
            button::Status::Hovered => skin.accent_hover,
            button::Status::Pressed => skin.accent_hover,
            _ => skin.accent,
        };
        button::Style {
            background: Some(color.into()),
            ..filled(skin, color)
        }
    }
}

/// Silent button: transparent until hovered (rail items, icon actions).
pub fn ghost_button(skin: Skin) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
            button::Status::Disabled => None,
            button::Status::Active => None,
        },
        text_color: skin.text_muted,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Tightly packed segment inside a bordered control group.
pub fn segment_button(
    skin: Skin,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = if active {
            Some(skin.surface_alt.into())
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
                _ => None,
            }
        };
        button::Style {
            background,
            text_color: if active { skin.text } else { skin.text_muted },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Canvas tool toggle inside the command-bar tool group.
///
/// The active tool keeps the accent tint so the current mode is readable at a glance, mirroring
/// the rail buttons.
pub fn tool_button(skin: Skin, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = if active {
            Some(skin.accent_soft.into())
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
                _ => None,
            }
        };
        button::Style {
            background,
            text_color: if active { skin.accent } else { skin.text_muted },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Rail entry: highlighted with the accent tint when its panel is open.
pub fn rail_button(skin: Skin, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = if active {
            Some(skin.accent_soft.into())
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
                _ => None,
            }
        };
        button::Style {
            background,
            text_color: if active { skin.accent } else { skin.text_faint },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 9.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Neutral pill button used for the render-backend chip.
pub fn chip_button(skin: Skin) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
            _ => Some(skin.surface_alt.into()),
        },
        text_color: skin.text_muted,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Outlined neutral button (secondary actions inside dialogs).
pub fn outline_button(skin: Skin) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => Some(skin.hover.into()),
            _ => Some(skin.surface.into()),
        },
        text_color: skin.text_muted,
        border: Border {
            color: skin.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Vertical hairline used inside horizontal rows.
pub fn divider<'a>(skin: Skin, height: f32) -> Element<'a, Message> {
    container(iced::widget::Space::new())
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(height))
        .style(hairline(skin))
        .into()
}

// ---------------------------------------------------------------------------
// Vector icons
// ---------------------------------------------------------------------------

/// Icons drawn on a 24x24 grid and stroked with a 1.6 unit hairline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    ChevronLeft,
    ChevronRight,
    Minus,
    Plus,
    Search,
    Sliders,
    Theme,
    Close,
    Expand,
    Grid,
    List,
    File,
    Clock,
    Folder,
    /// Text/graphics selection tool (arrow pointer).
    Cursor,
    /// Panning tool (open hand).
    Hand,
    /// Start a presentation from the current page.
    Play,
    /// Start a presentation from the first page.
    PlayFirst,
}

/// A canvas program that paints one [`Glyph`].
#[derive(Debug, Clone, Copy)]
pub struct Icon {
    glyph: Glyph,
    color: Color,
    thickness: f32,
}

impl Icon {
    pub fn new(glyph: Glyph, color: Color) -> Self {
        Self {
            glyph,
            color,
            thickness: 1.8,
        }
    }

    /// Render the icon as a square element.
    pub fn view<'a>(self, size: f32) -> Element<'a, Message> {
        iced::widget::canvas(self)
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into()
    }
}

impl canvas::Program<Message> for Icon {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let side = bounds.width.min(bounds.height);
        if side <= 0.0 {
            return Vec::new();
        }
        let mut frame = Frame::new(renderer, bounds.size());
        let pen = Pen {
            scale: side / 24.0,
            offset_x: (bounds.width - side) / 2.0,
            offset_y: (bounds.height - side) / 2.0,
        };
        let (strokes, fills) = pen.shapes(self.glyph);

        let stroke = Stroke {
            width: self.thickness * pen.scale,
            ..Stroke::default()
        }
        .with_color(self.color)
        .with_line_cap(LineCap::Round)
        .with_line_join(LineJoin::Round);

        for path in &fills {
            frame.fill(path, self.color);
        }
        for path in &strokes {
            frame.stroke(path, stroke);
        }
        vec![frame.into_geometry()]
    }
}

struct Pen {
    scale: f32,
    offset_x: f32,
    offset_y: f32,
}

impl Pen {
    fn point(&self, x: f32, y: f32) -> Point {
        Point::new(
            self.offset_x + x * self.scale,
            self.offset_y + y * self.scale,
        )
    }

    fn polyline(&self, points: &[(f32, f32)], closed: bool) -> Path {
        let start = self.point(points[0].0, points[0].1);
        let rest: Vec<Point> = points[1..]
            .iter()
            .map(|(x, y)| self.point(*x, *y))
            .collect();
        Path::new(|builder| {
            builder.move_to(start);
            for point in &rest {
                builder.line_to(*point);
            }
            if closed {
                builder.close();
            }
        })
    }

    fn circle(&self, x: f32, y: f32, radius: f32) -> Path {
        Path::circle(self.point(x, y), radius * self.scale)
    }

    fn round_rect(&self, x: f32, y: f32, width: f32, height: f32, radius: f32) -> Path {
        Path::rounded_rectangle(
            self.point(x, y),
            Size::new(width * self.scale, height * self.scale),
            iced::border::Radius::from(radius * self.scale),
        )
    }

    /// Pie slice used for the half-filled theme glyph.
    fn pie(&self, cx: f32, cy: f32, radius: f32, start_deg: f32, end_deg: f32) -> Path {
        let steps = 24;
        let center = self.point(cx, cy);
        let points: Vec<Point> = (0..=steps)
            .map(|step| {
                let angle =
                    (start_deg + (end_deg - start_deg) * step as f32 / steps as f32).to_radians();
                self.point(cx + radius * angle.cos(), cy + radius * angle.sin())
            })
            .collect();
        Path::new(|builder| {
            builder.move_to(center);
            for point in &points {
                builder.line_to(*point);
            }
            builder.close();
        })
    }

    fn shapes(&self, glyph: Glyph) -> (Vec<Path>, Vec<Path>) {
        match glyph {
            Glyph::ChevronLeft => (
                vec![self.polyline(&[(15.0, 5.5), (9.0, 12.0), (15.0, 18.5)], false)],
                Vec::new(),
            ),
            Glyph::ChevronRight => (
                vec![self.polyline(&[(9.0, 5.5), (15.0, 12.0), (9.0, 18.5)], false)],
                Vec::new(),
            ),
            Glyph::Minus => (
                vec![self.polyline(&[(6.0, 12.0), (18.0, 12.0)], false)],
                Vec::new(),
            ),
            Glyph::Plus => (
                vec![
                    self.polyline(&[(12.0, 6.0), (12.0, 18.0)], false),
                    self.polyline(&[(6.0, 12.0), (18.0, 12.0)], false),
                ],
                Vec::new(),
            ),
            Glyph::Search => (
                vec![
                    self.circle(10.5, 10.5, 6.6),
                    self.polyline(&[(15.3, 15.3), (20.0, 20.0)], false),
                ],
                Vec::new(),
            ),
            Glyph::Sliders => (
                vec![
                    self.polyline(&[(4.0, 7.0), (20.0, 7.0)], false),
                    self.polyline(&[(4.0, 12.0), (20.0, 12.0)], false),
                    self.polyline(&[(4.0, 17.0), (20.0, 17.0)], false),
                ],
                vec![
                    self.circle(9.0, 7.0, 2.1),
                    self.circle(15.0, 12.0, 2.1),
                    self.circle(7.5, 17.0, 2.1),
                ],
            ),
            Glyph::Theme => (
                vec![self.circle(12.0, 12.0, 8.0)],
                vec![self.pie(12.0, 12.0, 7.6, 90.0, 270.0)],
            ),
            Glyph::Close => (
                vec![
                    self.polyline(&[(5.5, 5.5), (18.5, 18.5)], false),
                    self.polyline(&[(18.5, 5.5), (5.5, 18.5)], false),
                ],
                Vec::new(),
            ),
            // Four corner brackets: the "fit to page" affordance from the design.
            Glyph::Expand => (
                vec![
                    self.polyline(&[(3.0, 8.0), (3.0, 5.0), (5.0, 3.0), (8.0, 3.0)], false),
                    self.polyline(&[(16.0, 3.0), (19.0, 3.0), (21.0, 5.0), (21.0, 8.0)], false),
                    self.polyline(
                        &[(21.0, 16.0), (21.0, 19.0), (19.0, 21.0), (16.0, 21.0)],
                        false,
                    ),
                    self.polyline(&[(8.0, 21.0), (5.0, 21.0), (3.0, 19.0), (3.0, 16.0)], false),
                ],
                Vec::new(),
            ),
            Glyph::Grid => (
                vec![
                    self.round_rect(4.0, 4.0, 7.0, 7.0, 1.6),
                    self.round_rect(13.0, 4.0, 7.0, 7.0, 1.6),
                    self.round_rect(4.0, 13.0, 7.0, 7.0, 1.6),
                    self.round_rect(13.0, 13.0, 7.0, 7.0, 1.6),
                ],
                Vec::new(),
            ),
            Glyph::List => (
                vec![
                    self.polyline(&[(9.0, 6.5), (19.5, 6.5)], false),
                    self.polyline(&[(9.0, 12.0), (19.5, 12.0)], false),
                    self.polyline(&[(9.0, 17.5), (19.5, 17.5)], false),
                ],
                vec![
                    self.circle(5.0, 6.5, 1.2),
                    self.circle(5.0, 12.0, 1.2),
                    self.circle(5.0, 17.5, 1.2),
                ],
            ),
            Glyph::File => (
                vec![
                    self.polyline(
                        &[
                            (5.0, 3.5),
                            (14.0, 3.5),
                            (19.0, 8.5),
                            (19.0, 20.5),
                            (5.0, 20.5),
                        ],
                        true,
                    ),
                    self.polyline(&[(14.0, 3.5), (14.0, 8.5), (19.0, 8.5)], false),
                ],
                Vec::new(),
            ),
            Glyph::Clock => (
                vec![
                    self.circle(12.0, 12.0, 8.0),
                    self.polyline(&[(12.0, 7.5), (12.0, 12.5), (15.5, 14.5)], false),
                ],
                Vec::new(),
            ),
            Glyph::Folder => (
                vec![self.polyline(
                    &[
                        (3.5, 19.5),
                        (3.5, 5.5),
                        (10.0, 5.5),
                        (12.0, 8.0),
                        (20.5, 8.0),
                        (20.5, 19.5),
                    ],
                    true,
                )],
                Vec::new(),
            ),
            Glyph::Cursor => (
                Vec::new(),
                vec![self.polyline(
                    &[(4.0, 4.0), (11.07, 21.0), (13.58, 13.61), (21.0, 11.07)],
                    true,
                )],
            ),
            Glyph::Hand => (
                Vec::new(),
                vec![
                    self.round_rect(6.9, 7.0, 2.3, 7.0, 1.15),
                    self.round_rect(9.9, 5.6, 2.3, 8.4, 1.15),
                    self.round_rect(12.9, 6.0, 2.3, 8.0, 1.15),
                    self.round_rect(15.9, 7.4, 2.3, 6.6, 1.15),
                    self.round_rect(6.0, 11.4, 13.2, 8.6, 4.3),
                ],
            ),
            Glyph::Play => (
                Vec::new(),
                vec![self.polyline(&[(7.0, 4.5), (19.0, 12.0), (7.0, 19.5)], true)],
            ),
            Glyph::PlayFirst => (
                Vec::new(),
                vec![
                    self.round_rect(4.0, 4.5, 2.2, 15.0, 0.8),
                    self.polyline(&[(8.0, 4.5), (20.0, 12.0), (8.0, 19.5)], true),
                ],
            ),
        }
    }
}
