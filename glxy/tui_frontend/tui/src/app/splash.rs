//! A short, non-blocking spiral galaxy above the empty composer.
use crate::color::is_light;
use crate::terminal_palette::best_color;
use crate::terminal_palette::default_bg;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::style::Style;
use ratatui::style::Stylize;
use std::time::Duration;
use std::time::Instant;

const HEIGHT: u16 = 9;
const WIDTH: u16 = 67;
const FRAME: Duration = Duration::from_millis(66);

pub(super) struct Splash {
    started: Instant,
    colors: [Color; 5],
}

impl Splash {
    pub(super) fn new() -> Self {
        let palette = if default_bg().is_some_and(is_light) {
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
        Self {
            started: Instant::now(),
            colors: palette.map(best_color),
        }
    }

    pub(super) fn frame(&self, width: u16, spare: u16) -> Option<Duration> {
        let age = self.started.elapsed();
        (age < Duration::from_secs(5) && width >= WIDTH && spare >= HEIGHT + 3).then_some(age)
    }
}

impl super::App {
    pub(super) fn draw_chat(&mut self, tui: &mut crate::tui::Tui) -> std::io::Result<()> {
        use crate::render::renderable::Renderable;
        let size = tui.terminal.size()?;
        let height = self.chat_widget.desired_height(size.width);
        let splash = self.splash.as_ref().and_then(|s| {
            s.frame(size.width, size.height.saturating_sub(height))
                .map(|age| (s, age))
        });
        let extra = if splash.is_some() {
            tui.frame_requester().schedule_frame_in(FRAME);
            HEIGHT
        } else {
            0
        };
        tui.draw(height.saturating_add(extra), |frame| {
            let mut area = frame.area();
            if let Some((s, age)) = splash
                && area.height >= HEIGHT
                && area.width >= WIDTH
            {
                render(area, frame.buffer, &s.colors, age);
                area.y += HEIGHT;
                area.height -= HEIGHT;
            }
            self.chat_widget.render(area, frame.buffer);
            if let Some((x, y)) = self.chat_widget.cursor_pos(area) {
                frame.set_cursor_position((x, y));
            }
        })
    }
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
    let left = area.x + (area.width - WIDTH) / 2;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_terminals_and_expired_animation_leave_the_composer_alone() {
        let mut splash = Splash::new();
        assert!(splash.frame(WIDTH - 1, 25).is_none());
        assert!(splash.frame(80, HEIGHT).is_none());
        assert!(splash.frame(80, 25).is_some());
        splash.started -= Duration::from_secs(6);
        assert!(splash.frame(80, 25).is_none());
    }

    #[test]
    fn spiral_frames() {
        let mut output = String::new();
        for sec in [0, 3] {
            let area = Rect::new(1, 2, WIDTH, HEIGHT);
            let mut buf = Buffer::empty(area);
            render(area, &mut buf, &[Color::Reset; 5], Duration::from_secs(sec));
            for row in buf.content.chunks_exact(usize::from(WIDTH)) {
                let line = row
                    .iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>();
                output.push_str(line.trim_end());
                output.push('\n');
            }
        }
        insta::assert_snapshot!(output);
    }
}
