use std::time::Instant;

use crate::gfx::{FontKey, Rect, Renderer, TextAlign};
use crate::platform::{self, Modifiers};
use crate::theme::{Color, Palette};

#[derive(Clone, Debug)]
pub struct TextInput {
    pub text: String,
    pub placeholder: String,
    pub cursor: usize,
    pub anchor: Option<usize>,
    pub scroll_x: f32,
    pub focused: bool,
    pub last_blink: Instant,
    dragging: bool,
}

impl TextInput {
    pub fn new(placeholder: impl Into<String>) -> Self {
        Self {
            text: String::new(),
            placeholder: placeholder.into(),
            cursor: 0,
            anchor: None,
            scroll_x: 0.0,
            focused: false,
            last_blink: Instant::now(),
            dragging: false,
        }
    }

    pub fn set_text(&mut self, value: impl Into<String>, select_all: bool) {
        self.text = value.into();
        self.cursor = self.text.len();
        self.anchor = if select_all && !self.text.is_empty() {
            Some(0)
        } else {
            None
        };
        self.scroll_x = 0.0;
        self.last_blink = Instant::now();
    }

    pub fn focus(&mut self, select_all: bool) {
        self.focused = true;
        self.last_blink = Instant::now();
        if select_all && !self.text.is_empty() {
            self.anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub fn blur(&mut self) {
        self.focused = false;
        self.dragging = false;
        self.anchor = None;
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        if a == self.cursor {
            None
        } else if a < self.cursor {
            Some((a, self.cursor))
        } else {
            Some((self.cursor, a))
        }
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((start, end)) = self.selection_range() {
            self.text.replace_range(start..end, "");
            self.cursor = start;
            self.anchor = None;
            true
        } else {
            false
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        let pos = self.cursor.min(self.text.len());
        self.text.insert_str(pos, s);
        self.cursor = pos + s.len();
        self.anchor = None;
        self.focused = true;
        self.last_blink = Instant::now();
    }

    pub fn on_char(&mut self, ch: char, mods: Modifiers) -> bool {
        if !self.focused || mods.ctrl || mods.alt {
            return false;
        }
        if ch.is_control() {
            return false;
        }
        self.delete_selection();
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
        self.last_blink = Instant::now();
        true
    }

    pub fn on_key_down(&mut self, vk: u16, mods: Modifiers) -> (bool, bool) {
        if !self.focused {
            return (false, false);
        }
        self.last_blink = Instant::now();

        const VK_BACK: u16 = 0x08;
        const VK_END: u16 = 0x23;
        const VK_HOME: u16 = 0x24;
        const VK_LEFT: u16 = 0x25;
        const VK_RIGHT: u16 = 0x27;
        const VK_DELETE: u16 = 0x2E;

        if mods.ctrl {
            match vk as u8 {
                b'A' => {
                    self.anchor = Some(0);
                    self.cursor = self.text.len();
                    return (true, false);
                }
                b'C' => {
                    if let Some((s, e)) = self.selection_range() {
                        platform::set_clipboard_text(&self.text[s..e]);
                    }
                    return (true, false);
                }
                b'X' => {
                    if let Some((s, e)) = self.selection_range() {
                        platform::set_clipboard_text(&self.text[s..e]);
                        self.delete_selection();
                        return (true, true);
                    }
                    return (true, false);
                }
                b'V' => {
                    if let Some(clip) = platform::get_clipboard_text() {
                        let clean: String = clip.chars().filter(|c| *c != '\r' && *c != '\n').collect();
                        if !clean.is_empty() {
                            self.delete_selection();
                            self.text.insert_str(self.cursor, &clean);
                            self.cursor += clean.len();
                            return (true, true);
                        }
                    }
                    return (true, false);
                }
                _ => {}
            }
        }

        match vk {
            VK_LEFT => {
                let next = if mods.ctrl {
                    prev_word_boundary(&self.text, self.cursor)
                } else {
                    prev_char_boundary(&self.text, self.cursor)
                };
                self.move_cursor(next, mods.shift);
                (true, false)
            }
            VK_RIGHT => {
                let next = if mods.ctrl {
                    next_word_boundary(&self.text, self.cursor)
                } else {
                    next_char_boundary(&self.text, self.cursor)
                };
                self.move_cursor(next, mods.shift);
                (true, false)
            }
            VK_HOME => {
                self.move_cursor(0, mods.shift);
                (true, false)
            }
            VK_END => {
                self.move_cursor(self.text.len(), mods.shift);
                (true, false)
            }
            VK_BACK => {
                if self.delete_selection() {
                    return (true, true);
                }
                if self.cursor > 0 {
                    let prev = if mods.ctrl {
                        prev_word_boundary(&self.text, self.cursor)
                    } else {
                        prev_char_boundary(&self.text, self.cursor)
                    };
                    self.text.replace_range(prev..self.cursor, "");
                    self.cursor = prev;
                    return (true, true);
                }
                (true, false)
            }
            VK_DELETE => {
                if self.delete_selection() {
                    return (true, true);
                }
                if self.cursor < self.text.len() {
                    let next = if mods.ctrl {
                        next_word_boundary(&self.text, self.cursor)
                    } else {
                        next_char_boundary(&self.text, self.cursor)
                    };
                    self.text.replace_range(self.cursor..next, "");
                    return (true, true);
                }
                (true, false)
            }
            _ => (false, false),
        }
    }

    fn move_cursor(&mut self, pos: usize, extend_sel: bool) {
        if extend_sel {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else if let Some((s, e)) = self.selection_range() {
            self.cursor = if pos < self.cursor { s } else { e };
            self.anchor = None;
            return;
        } else {
            self.anchor = None;
        }
        self.cursor = pos.min(self.text.len());
    }

    pub fn on_mouse_down(&mut self, gfx: &Renderer, font: FontKey, text_rect: Rect, x: f32, mods: Modifiers) {
        self.focused = true;
        self.dragging = true;
        self.last_blink = Instant::now();
        let pos = self.hit_test_x(gfx, font, x - text_rect.x + self.scroll_x);
        if mods.shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
            self.cursor = pos;
        } else {
            self.anchor = Some(pos);
            self.cursor = pos;
        }
    }

    pub fn on_mouse_move(&mut self, gfx: &Renderer, font: FontKey, text_rect: Rect, x: f32) {
        if !self.dragging {
            return;
        }
        self.cursor = self.hit_test_x(gfx, font, x - text_rect.x + self.scroll_x);
    }

    pub fn on_mouse_up(&mut self) {
        self.dragging = false;
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    fn hit_test_x(&self, gfx: &Renderer, font: FontKey, local_x: f32) -> usize {
        let Some(layout) = gfx.create_single_line_layout(&self.text, font) else {
            return self.text.len();
        };
        let utf16_pos = Renderer::hit_test_layout_x(&layout, local_x);
        utf16_offset_to_byte(&self.text, utf16_pos)
    }

    pub fn draw(&mut self, gfx: &Renderer, rect: Rect, font: FontKey, pal: &Palette) {
        if self.text.is_empty() {
            if !self.placeholder.is_empty() {
                let ph_r = if self.focused {
                    Rect::new(rect.x + 5.0, rect.y, (rect.w - 5.0).max(4.0), rect.h)
                } else {
                    rect
                };
                gfx.draw_text(&self.placeholder, ph_r, font, pal.text_dim, TextAlign::Left);
            }
            if self.focused {
                self.draw_caret(gfx, rect, rect.x + 1.0, pal.text_primary);
            }
            return;
        }

        let Some(layout) = gfx.create_single_line_layout(&self.text, font) else {
            gfx.draw_text(&self.text, rect, font, pal.text_primary, TextAlign::Left);
            return;
        };

        let cursor_u16 = byte_to_utf16_offset(&self.text, self.cursor);
        let caret_x = Renderer::caret_x_in_layout(&layout, cursor_u16);

        let pad = 4.0;
        if caret_x - self.scroll_x > rect.w - pad {
            self.scroll_x = (caret_x - rect.w + pad).max(0.0);
        } else if caret_x - self.scroll_x < 0.0 {
            self.scroll_x = (caret_x - pad).max(0.0);
        }

        gfx.push_clip(rect);

        if let Some((s, e)) = self.selection_range() {
            let s16 = byte_to_utf16_offset(&self.text, s);
            let e16 = byte_to_utf16_offset(&self.text, e);
            let x0 = rect.x + Renderer::caret_x_in_layout(&layout, s16) - self.scroll_x;
            let x1 = rect.x + Renderer::caret_x_in_layout(&layout, e16) - self.scroll_x;
            if x1 > x0 {
                gfx.fill_rounded_rect(
                    Rect::new(x0, rect.y + 3.0, x1 - x0, (rect.h - 6.0).max(12.0)),
                    3.0,
                    pal.selection_fill,
                );
            }
        }

        let text_draw_rect = Rect::new(rect.x - self.scroll_x, rect.y, rect.w + self.scroll_x + 4000.0, rect.h);
        gfx.draw_text(&self.text, text_draw_rect, font, pal.text_primary, TextAlign::Left);

        if self.focused {
            self.draw_caret(gfx, rect, rect.x + caret_x - self.scroll_x, pal.text_primary);
        }

        gfx.pop_clip();
    }

    fn draw_caret(&self, gfx: &Renderer, rect: Rect, x: f32, caret_color: Color) {
        let elapsed = self.last_blink.elapsed().as_millis();
        if (elapsed / 530) % 2 == 0 {
            let cy = rect.y + 4.0;
            let ch = (rect.h - 8.0).max(10.0);
            gfx.fill_rect(Rect::new(x.round(), cy, 1.5, ch), caret_color);
        }
    }
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i >= s.len() {
        return s.len();
    }
    i += 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn prev_word_boundary(s: &str, idx: usize) -> usize {
    let mut i = prev_char_boundary(s, idx);
    while i > 0 && !s[..i].chars().next_back().map(is_word_char).unwrap_or(false) {
        i = prev_char_boundary(s, i);
    }
    while i > 0 && s[..i].chars().next_back().map(is_word_char).unwrap_or(false) {
        i = prev_char_boundary(s, i);
    }
    i
}

fn next_word_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s[i..].chars().next().map(is_word_char).unwrap_or(false) {
        i = next_char_boundary(s, i);
    }
    while i < s.len() && s[i..].chars().next().map(is_word_char).unwrap_or(false) {
        i = next_char_boundary(s, i);
    }
    i
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn byte_to_utf16_offset(s: &str, byte_idx: usize) -> u32 {
    s[..byte_idx.min(s.len())].encode_utf16().count() as u32
}

fn utf16_offset_to_byte(s: &str, utf16_pos: u32) -> usize {
    let mut units = 0u32;
    for (byte_idx, ch) in s.char_indices() {
        if units >= utf16_pos {
            return byte_idx;
        }
        units += ch.len_utf16() as u32;
    }
    s.len()
}
