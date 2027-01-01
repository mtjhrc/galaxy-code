//! Draws the inline viewport that holds the chat composer.
use crate::render::renderable::Renderable;
use crate::tui;

impl super::App {
    /// Sizes the inline viewport to the chat widget and renders it.
    pub(super) fn draw_chat(&mut self, tui: &mut tui::Tui) -> std::io::Result<()> {
        let size = tui.terminal.size()?;
        let height = self.chat_widget.desired_height(size.width);
        tui.draw(height, |frame| {
            let area = frame.area();
            self.chat_widget.render(area, frame.buffer);
            if let Some((x, y)) = self.chat_widget.cursor_pos(area) {
                frame.set_cursor_position((x, y));
            }
        })?;
        self.paint_welcome(tui);
        Ok(())
    }
}
