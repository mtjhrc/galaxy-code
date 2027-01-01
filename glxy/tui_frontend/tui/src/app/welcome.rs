//! Animated galaxy logo printed at the top of a fresh session.
//!
//! The logo is inserted into history once, like any other transcript line, and
//! then repainted in place while it is still the newest content on screen. The
//! animation stops on the first keystroke and the last frame stays put, so the
//! logo remains readable and scrolls away with the rest of the transcript.
use crate::color::is_light;
use crate::insert_history::write_history_line;
use crate::terminal_palette::best_color;
use crate::terminal_palette::default_bg;
use crate::version::GALAXY_CODE_VERSION;
use crossterm::cursor::MoveTo;
use crossterm::cursor::RestorePosition;
use crossterm::cursor::SavePosition;
use crossterm::queue;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::text::Span;
use std::io::Write as _;
use std::time::Duration;
use std::time::Instant;

const HEIGHT: u16 = 9;
const WIDTH: u16 = 67;
const FRAME: Duration = Duration::from_millis(66);

pub(super) struct Welcome {
    started: Instant,
    /// Screen row of the first logo line, captured when it was printed.
    top: u16,
    /// Age the spin stopped at, set on the first keystroke or the first line of
    /// transcript that arrives after the logo.
    frozen_at: Option<Duration>,
    /// History inserts that landed after the logo.
    trailing_inserts: u16,
}

impl Welcome {
    fn new(top: u16) -> Self {
        Self {
            started: Instant::now(),
            top,
            frozen_at: None,
            trailing_inserts: 0,
        }
    }

    /// Whether the logo should keep spinning.
    fn animating(&self) -> bool {
        self.frozen_at.is_none()
    }

    /// Stops the animation at the current frame. Returns `true` only for the
    /// call that actually froze it, so callers can skip a redundant redraw.
    fn freeze(&mut self) -> bool {
        if self.frozen_at.is_some() {
            return false;
        }
        self.frozen_at = Some(self.started.elapsed());
        true
    }

    fn age(&self) -> Duration {
        self.frozen_at.unwrap_or_else(|| self.started.elapsed())
    }
}

impl super::App {
    /// Prints the logo above the first transcript lines of a fresh session.
    pub(super) fn insert_welcome_logo(&mut self, tui: &mut crate::tui::Tui) {
        let width = tui.terminal.last_known_screen_size.width;
        if width < WIDTH {
            return;
        }
        let top = tui.terminal.viewport_area.top();
        tui.insert_history_lines(logo_lines(Duration::ZERO));
        self.welcome = Some(Welcome::new(top));
    }

    /// Records that transcript lines were inserted; the logo stops spinning as
    /// soon as anything is printed below it, because those lines scroll it.
    pub(super) fn note_welcome_history_insert(&mut self) {
        let Some(welcome) = self.welcome.as_mut() else {
            return;
        };
        welcome.trailing_inserts += 1;
        if welcome.trailing_inserts > 1 {
            welcome.freeze();
        }
    }

    /// Freezes the banner on the first keystroke. Returns `true` when the
    /// animation actually stopped so the caller can request a redraw.
    pub(super) fn freeze_welcome(&mut self) -> bool {
        self.welcome.as_mut().is_some_and(Welcome::freeze)
    }

    /// Repaints the next logo frame while the animation is still running.
    ///
    /// The logo lives outside the viewport, so it is written straight to the
    /// terminal instead of going through the ratatui diff.
    pub(super) fn paint_welcome(&mut self, tui: &mut crate::tui::Tui) {
        let Some(welcome) = self.welcome.as_ref() else {
            return;
        };
        if !welcome.animating() || tui.terminal.viewport_area.top() < welcome.top + HEIGHT {
            return;
        }
        let age = welcome.age();
        let top = welcome.top;
        if let Err(err) = paint(tui, &logo_lines(age), top) {
            tracing::warn!(error = %err, "failed to repaint the welcome logo");
            if let Some(welcome) = self.welcome.as_mut() {
                welcome.freeze();
            }
            return;
        }
        tui.frame_requester().schedule_frame_in(FRAME);
    }
}

/// Writes `lines` at `top`, leaving the cursor where it was.
fn paint(tui: &mut crate::tui::Tui, lines: &[Line<'static>], top: u16) -> std::io::Result<()> {
    let width = usize::from(WIDTH);
    let writer = tui.terminal.backend_mut();
    queue!(writer, SavePosition)?;
    for (row, line) in lines.iter().enumerate() {
        queue!(writer, MoveTo(0, top + row as u16))?;
        write_history_line(writer, line, width)?;
    }
    queue!(writer, RestorePosition)?;
    writer.flush()
}

fn palette() -> [Color; 5] {
    let rgb = if default_bg().is_some_and(is_light) {
        [
            (130, 130, 165),
            (90, 72, 187),
            (22, 119, 155),
            (173, 48, 124),
            (173, 82, 18),
        ]
    } else {
        [
            (90, 89, 145),
            (153, 123, 246),
            (102, 222, 247),
            (252, 142, 202),
            (255, 212, 143),
        ]
    };
    rgb.map(best_color)
}

/// Renders one frame of the logo as left-aligned, colored lines.
fn logo_lines(age: Duration) -> Vec<Line<'static>> {
    let area = Rect::new(0, 0, WIDTH, HEIGHT);
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &palette(), age);
    into_lines(&buf)
}

/// Flattens the rendered buffer into lines, merging neighbouring cells that
/// share a style into a single span and dropping trailing blanks.
fn into_lines(buf: &Buffer) -> Vec<Line<'static>> {
    let area = *buf.area();
    let mut lines = Vec::with_capacity(usize::from(area.height));
    for y in area.y..area.bottom() {
        let row = (area.x..area.right())
            .map(|x| &buf[(x, y)])
            .collect::<Vec<_>>();
        let used = row
            .iter()
            .rposition(|cell| cell.symbol() != " ")
            .map_or(0, |index| index + 1);
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut pending: Option<(Color, Modifier, String)> = None;
        for cell in &row[..used] {
            match &mut pending {
                Some((fg, modifier, text)) if *fg == cell.fg && *modifier == cell.modifier => {
                    text.push_str(cell.symbol());
                }
                _ => {
                    if let Some((fg, modifier, text)) = pending.take() {
                        spans.push(Span::styled(
                            text,
                            Style::new().fg(fg).add_modifier(modifier),
                        ));
                    }
                    pending = Some((cell.fg, cell.modifier, cell.symbol().to_string()));
                }
            }
        }
        if let Some((fg, modifier, text)) = pending {
            spans.push(Span::styled(
                text,
                Style::new().fg(fg).add_modifier(modifier),
            ));
        }
        lines.push(Line::from(spans));
    }
    lines
}

// One terminal cell contains a 2 by 4 braille grid. Project the inclined
// stellar disk into that grid and accumulate light before drawing each cell.
fn render(area: Rect, buf: &mut Buffer, colors: &[Color; 5], age: Duration) {
    const DOTS: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];
    const TITLE: [&str; 3] = [
        "▄▀▀▀ ▄▀▀▄ █    ▄▀▀▄ ▀▄ ▄▀ ▀▄ ▄▀",
        "█ ▄▄ █▄▄█ █    █▄▄█  ▄█▄   ▀█▀",
        "▀▄▄▀ █  █ █▄▄▄ █  █ ▄▀ ▀▄   █",
    ];
    let left = area.x;
    let top = area.y;
    let time = age.as_secs_f32();
    let mut dots = [[0u8; 33]; HEIGHT as usize];
    let mut seed = 41_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.0
    };
    for star in 0..1090 {
        let r = random().powf(1.65);
        let angle = (star % 2) as f32 * std::f32::consts::PI
            + 6.2 * r
            + (random() - 0.5) * 0.45
            + time * (0.69 - 0.22 * r);
        let (sin, cos) = angle.sin_cos();
        let x = cos * r * 29.0 + (random() - 0.5) * (2.0 + 9.0 * random().powi(4));
        let y = sin * r * 12.0 - x * 0.24 + (random() - 0.5) * (2.0 + 9.0 * random().powi(4));
        let x = 33.0 + x;
        let y = 18.0 + y;
        if (0.0..66.0).contains(&x) && (0.0..36.0).contains(&y) {
            let (x, y) = (x as usize, y as usize);
            dots[y / 4][x / 2] |= DOTS[y % 4][x % 2];
        }
    }
    for (row, line) in dots.iter().enumerate() {
        for (col, &bits) in line.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            let color = match bits.count_ones() {
                1 => colors[0],
                2 => colors[1],
                3..=4 => colors[2],
                5..=6 => colors[3],
                _ => colors[4],
            };
            let Some(glyph) = char::from_u32(0x2800 + u32::from(bits)) else {
                unreachable!("All 256 braille patterns are valid Unicode scalars")
            };
            buf[(left + col as u16, top + row as u16)]
                .set_char(glyph)
                .set_fg(color);
        }
    }
    for (x, y) in [
        (2, 2),
        (4, 6),
        (10, 1),
        (24, 7),
        (30, 1),
        (32, 5),
        (36, 7),
        (59, 1),
        (65, 7),
    ] {
        let pulse = (time * 2.7 + f32::from(x)).sin();
        let (star, color) = if pulse > 0.85 {
            ('✦', colors[4])
        } else if pulse > 0.1 {
            ('+', colors[2])
        } else {
            ('·', colors[0])
        };
        buf[(left + x, top + y)].set_char(star).set_fg(color);
    }
    for (row, line) in TITLE.iter().enumerate() {
        buf.set_string(
            left + 36,
            top + 2 + row as u16,
            line,
            Style::new()
                .fg([colors[2], colors[1], colors[3]][row])
                .bold(),
        );
    }
    buf.set_string(left + 41, top + 6, "───   C  O  D  E   ───", colors[3]);
    buf.set_string(
        left + 48,
        top + 7,
        format!("v{GALAXY_CODE_VERSION}"),
        Style::new().fg(colors[2]).bold(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_lines(age: Duration) -> Vec<String> {
        logo_lines(age)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn frames_advance_with_time() {
        assert_ne!(
            render_lines(Duration::ZERO),
            render_lines(Duration::from_secs(3))
        );
    }

    #[test]
    fn logo_is_left_aligned_and_has_no_trailing_blank_cells() {
        let lines = render_lines(Duration::ZERO);
        assert_eq!(lines.len(), usize::from(HEIGHT));
        assert!(
            lines
                .iter()
                .all(|line| line.chars().count() <= usize::from(WIDTH))
        );
        assert!(lines.iter().all(|line| !line.ends_with(' ')));
    }

    #[test]
    fn logo_carries_the_app_version() {
        assert!(
            render_lines(Duration::ZERO)
                .iter()
                .any(|line| line.contains(&format!("v{GALAXY_CODE_VERSION}")))
        );
    }

    #[test]
    fn freezing_pins_the_frame() {
        let mut welcome = Welcome::new(3);
        assert!(welcome.animating());
        assert!(welcome.freeze());
        assert!(!welcome.animating());
        assert!(!welcome.freeze());
        let frozen = welcome.age();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(welcome.age(), frozen);
    }

    #[test]
    fn spiral_frames() {
        let mut output = String::new();
        for sec in [0, 3] {
            output.push_str(&render_lines(Duration::from_secs(sec)).join("\n"));
            output.push('\n');
        }
        insta::assert_snapshot!(output);
    }
}
