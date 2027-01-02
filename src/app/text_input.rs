use std::time::Instant;

use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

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
    pub scroll_y: f32,
    pub focused: bool,
    pub steady_caret: bool,
    pub masked: bool,
    pub multiline: bool,
    pub last_blink: Instant,
    dragging: bool,
    rev: u64,
    last_wrapped_max_scroll: f32,
    cached_layout: Option<(u64, FontKey, u32, IDWriteTextLayout)>,
}

impl TextInput {
    pub fn new(placeholder: impl Into<String>) -> Self {
        Self {
            text: String::new(),
            placeholder: placeholder.into(),
            cursor: 0,
            anchor: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            focused: false,
            steady_caret: false,
            masked: false,
            multiline: false,
            last_blink: Instant::now(),
            dragging: false,
            rev: 0,
            last_wrapped_max_scroll: 0.0,
            cached_layout: None,
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    fn bump_rev(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    fn clamp_cursor(&self, idx: usize) -> usize {
        let mut i = idx.min(self.text.len());
        while i > 0 && !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    fn get_or_build_single_layout(&mut self, gfx: &Renderer, font: FontKey) -> Option<IDWriteTextLayout> {
        let mask_flag = if self.masked { 1u32 } else { 0u32 };
        if let Some((r, f, wbits, ref layout)) = self.cached_layout {
            if r == self.rev && f == font && wbits == (u32::MAX - mask_flag) {
                return Some(layout.clone());
            }
        }
        let layout = if self.masked {
            let masked_str: String = "•".repeat(self.text.chars().count());
            gfx.create_single_line_layout(&masked_str, font)?
        } else {
            gfx.create_single_line_layout(&self.text, font)?
        };
        self.cached_layout = Some((self.rev, font, u32::MAX - mask_flag, layout.clone()));
        Some(layout)
    }

    fn utf16_pos_for_byte(&self, byte_idx: usize) -> u32 {
        let clamped = self.clamp_cursor(byte_idx);
        if self.masked {
            self.text[..clamped].chars().count() as u32
        } else {
            byte_to_utf16_offset(&self.text, clamped)
        }
    }

    fn byte_for_utf16_pos(&self, utf16_pos: u32) -> usize {
        if self.masked {
            self.text
                .char_indices()
                .nth(utf16_pos as usize)
                .map(|(i, _)| i)
                .unwrap_or(self.text.len())
        } else {
            utf16_offset_to_byte(&self.text, utf16_pos)
        }
    }

    fn get_or_build_wrapped_layout(&mut self, gfx: &Renderer, font: FontKey, max_w: f32) -> Option<IDWriteTextLayout> {
        let wbits = max_w.max(20.0).to_bits();
        if let Some((r, f, wb, ref layout)) = self.cached_layout {
            if r == self.rev && f == font && wb == wbits {
                return Some(layout.clone());
            }
        }
        let layout = gfx.create_wrapped_layout(&self.text, font, max_w, 1000.0)?;
        self.cached_layout = Some((self.rev, font, wbits, layout.clone()));
        Some(layout)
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
        self.scroll_y = 0.0;
        self.last_blink = Instant::now();
        self.bump_rev();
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
        let a = self.clamp_cursor(self.anchor?);
        let c = self.clamp_cursor(self.cursor);
        if a == c {
            None
        } else if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((start, end)) = self.selection_range() {
            self.text.replace_range(start..end, "");
            self.cursor = start;
            self.anchor = None;
            if self.text.is_empty() {
                self.scroll_x = 0.0;
                self.scroll_y = 0.0;
            }
            self.bump_rev();
            true
        } else {
            false
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        let pos = self.clamp_cursor(self.cursor);
        if self.multiline {
            self.text.insert_str(pos, s);
            self.cursor = pos + s.len();
        } else {
            let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
            self.text.insert_str(pos, &clean);
            self.cursor = pos + clean.len();
        }
        self.anchor = None;
        self.focused = true;
        self.last_blink = Instant::now();
        self.bump_rev();
    }

    pub fn on_char(&mut self, ch: char, mods: Modifiers) -> bool {
        if !self.focused || mods.ctrl || mods.alt {
            return false;
        }
        if ch.is_control() {
            return false;
        }
        self.delete_selection();
        let pos = self.clamp_cursor(self.cursor);
        self.text.insert(pos, ch);
        self.cursor = pos + ch.len_utf8();
        self.last_blink = Instant::now();
        self.bump_rev();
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
                    if !self.masked {
                        if let Some((s, e)) = self.selection_range() {
                            platform::set_clipboard_text(&self.text[s..e]);
                        }
                    }
                    return (true, false);
                }
                b'X' => {
                    if let Some((s, e)) = self.selection_range() {
                        if !self.masked {
                            platform::set_clipboard_text(&self.text[s..e]);
                        }
                        self.delete_selection();
                        return (true, true);
                    }
                    return (true, false);
                }
                b'V' => {
                    let clip_opt = if self.multiline {
                        platform::get_clipboard_text_capped(1_048_576)
                    } else {
                        platform::get_clipboard_text_or_single_path(1_048_576)
                    };
                    if let Some(clip) = clip_opt {
                        let clean: String = if self.multiline {
                            clip.replace("\r\n", "\n").replace('\r', "\n")
                        } else {
                            clip.chars().filter(|c| *c != '\r' && *c != '\n').collect()
                        };
                        if !clean.is_empty() {
                            self.delete_selection();
                            let pos = self.clamp_cursor(self.cursor);
                            self.text.insert_str(pos, &clean);
                            self.cursor = pos + clean.len();
                            self.bump_rev();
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
                self.move_cursor_dir(next, mods.shift, -1);
                (true, false)
            }
            VK_RIGHT => {
                let next = if mods.ctrl {
                    next_word_boundary(&self.text, self.cursor)
                } else {
                    next_char_boundary(&self.text, self.cursor)
                };
                self.move_cursor_dir(next, mods.shift, 1);
                (true, false)
            }
            VK_HOME => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.clamp_cursor(self.cursor));
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = 0;
                (true, false)
            }
            VK_END => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.clamp_cursor(self.cursor));
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = self.text.len();
                (true, false)
            }
            VK_BACK => {
                if self.delete_selection() {
                    return (true, true);
                }
                let cur = self.clamp_cursor(self.cursor);
                if cur > 0 {
                    let prev = if mods.ctrl {
                        prev_word_boundary(&self.text, cur)
                    } else {
                        prev_char_boundary(&self.text, cur)
                    };
                    self.text.replace_range(prev..cur, "");
                    self.cursor = prev;
                    if self.text.is_empty() {
                        self.scroll_x = 0.0;
                        self.scroll_y = 0.0;
                    }
                    self.bump_rev();
                    return (true, true);
                }
                (true, false)
            }
            VK_DELETE => {
                if self.delete_selection() {
                    return (true, true);
                }
                let cur = self.clamp_cursor(self.cursor);
                if cur < self.text.len() {
                    let next = if mods.ctrl {
                        next_word_boundary(&self.text, cur)
                    } else {
                        next_char_boundary(&self.text, cur)
                    };
                    self.text.replace_range(cur..next, "");
                    if self.text.is_empty() {
                        self.scroll_x = 0.0;
                        self.scroll_y = 0.0;
                    }
                    self.bump_rev();
                    return (true, true);
                }
                (true, false)
            }
            _ => (false, false),
        }
    }

    fn move_cursor_dir(&mut self, pos: usize, extend_sel: bool, dir: i8) {
        let clamped = self.clamp_cursor(pos);
        if extend_sel {
            if self.anchor.is_none() {
                self.anchor = Some(self.clamp_cursor(self.cursor));
            }
        } else if let Some((s, e)) = self.selection_range() {
            self.cursor = if dir < 0 { s } else { e };
            self.anchor = None;
            return;
        } else {
            self.anchor = None;
        }
        self.cursor = clamped;
    }

    pub fn on_mouse_down(&mut self, gfx: &Renderer, font: FontKey, text_rect: Rect, x: f32, mods: Modifiers) {
        self.focused = true;
        self.dragging = true;
        self.last_blink = Instant::now();
        let pos = self.hit_test_x(gfx, font, x - text_rect.x + self.scroll_x);
        if mods.shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.clamp_cursor(self.cursor));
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

    fn hit_test_x(&mut self, gfx: &Renderer, font: FontKey, local_x: f32) -> usize {
        let Some(layout) = self.get_or_build_single_layout(gfx, font) else {
            return self.text.len();
        };
        let utf16_pos = Renderer::hit_test_layout_x(&layout, local_x);
        self.byte_for_utf16_pos(utf16_pos)
    }

    pub fn draw(&mut self, gfx: &Renderer, rect: Rect, font: FontKey, pal: &Palette) {
        if self.text.is_empty() {
            self.scroll_x = 0.0;
            if !self.placeholder.is_empty() {
                gfx.draw_text(&self.placeholder, rect, font, pal.text_dim, TextAlign::Left);
            }
            if self.focused {
                self.draw_caret(gfx, rect, rect.x + 1.0, font, pal.text_primary);
            }
            return;
        }

        let Some(layout) = self.get_or_build_single_layout(gfx, font) else {
            gfx.draw_text(&self.text, rect, font, pal.text_primary, TextAlign::Left);
            return;
        };

        let cur = self.clamp_cursor(self.cursor);
        let cursor_u16 = self.utf16_pos_for_byte(cur);
        let caret_x = Renderer::caret_x_in_layout(&layout, cursor_u16);
        let (text_w, _) = Renderer::layout_size(&layout);

        let pad = 4.0;
        let max_scroll = (text_w - rect.w + pad).max(0.0);
        self.scroll_x = self.scroll_x.min(max_scroll).max(0.0);
        if caret_x - self.scroll_x > rect.w - pad {
            self.scroll_x = (caret_x - rect.w + pad).clamp(0.0, max_scroll);
        } else if caret_x - self.scroll_x < 0.0 {
            self.scroll_x = if caret_x <= pad { 0.0 } else { (caret_x - pad).max(0.0) };
        }

        gfx.push_clip(rect);

        if let Some((s, e)) = self.selection_range() {
            let s16 = self.utf16_pos_for_byte(s);
            let e16 = self.utf16_pos_for_byte(e);
            let x0 = rect.x + Renderer::caret_x_in_layout(&layout, s16) - self.scroll_x;
            let x1 = rect.x + Renderer::caret_x_in_layout(&layout, e16) - self.scroll_x;
            if x1 > x0 {
                let sel_h = (font_caret_height(font) + 4.0).min((rect.h - 4.0).max(12.0));
                let sel_y = rect.y + (rect.h - sel_h) * 0.5;
                gfx.fill_rounded_rect(
                    Rect::new(x0, sel_y, x1 - x0, sel_h),
                    3.0,
                    pal.selection_fill,
                );
            }
        }

        gfx.draw_text_layout(
            &layout,
            rect.x - self.scroll_x,
            rect.y + (rect.h - 64.0) * 0.5,
            pal.text_primary,
        );

        if self.focused {
            self.draw_caret(gfx, rect, rect.x + caret_x - self.scroll_x, font, pal.text_primary);
        }

        gfx.pop_clip();
    }

    pub fn scroll_wrapped(&mut self, delta_px: f32) {
        self.scroll_y = (self.scroll_y + delta_px).clamp(0.0, self.last_wrapped_max_scroll);
    }

    pub fn draw_wrapped(&mut self, gfx: &Renderer, rect: Rect, font: FontKey, pal: &Palette) {
        if self.text.is_empty() {
            self.scroll_y = 0.0;
            self.last_wrapped_max_scroll = 0.0;
            if !self.placeholder.is_empty() {
                gfx.draw_text_wrapped(&self.placeholder, rect, font, pal.text_dim);
            }
            if self.focused && rect.h > 4.0 {
                let blink_on = self.steady_caret || (self.last_blink.elapsed().as_millis() / 530) % 2 == 0;
                if blink_on {
                    let ch = font_caret_height(font).min((rect.h - 4.0).max(10.0));
                    gfx.push_clip(rect);
                    gfx.fill_rect(Rect::new(rect.x + 1.0, rect.y + 1.0, 1.5, ch), pal.text_primary);
                    gfx.pop_clip();
                }
            }
            return;
        }

        gfx.push_clip(rect);
        if let Some(layout) = self.get_or_build_wrapped_layout(gfx, font, rect.w) {
            let (_, content_h) = Renderer::layout_size(&layout);
            self.last_wrapped_max_scroll = (content_h - rect.h).max(0.0);
            self.scroll_y = self.scroll_y.clamp(0.0, self.last_wrapped_max_scroll);

            let cur = self.clamp_cursor(self.cursor);
            let cursor_u16 = byte_to_utf16_offset(&self.text, cur);
            let (cx, cy, ch) = Renderer::caret_pos_in_layout(&layout, cursor_u16);
            if self.focused {
                if cy + ch - self.scroll_y > rect.h {
                    self.scroll_y = (cy + ch - rect.h).clamp(0.0, self.last_wrapped_max_scroll);
                } else if cy - self.scroll_y < 0.0 {
                    self.scroll_y = cy.clamp(0.0, self.last_wrapped_max_scroll);
                }
            }
            let sy = self.scroll_y;
            if let Some((s, e)) = self.selection_range() {
                let s16 = byte_to_utf16_offset(&self.text, s);
                let e16 = byte_to_utf16_offset(&self.text, e);
                let (x0, y0, h0) = Renderer::caret_pos_in_layout(&layout, s16);
                let (x1, y1, h1) = Renderer::caret_pos_in_layout(&layout, e16);
                if (y1 - y0).abs() < 2.0 {
                    if x1 > x0 {
                        gfx.fill_rounded_rect(Rect::new(rect.x + x0, rect.y + y0 - sy, x1 - x0, h0), 2.5, pal.selection_fill);
                    }
                } else {
                    gfx.fill_rect(Rect::new(rect.x + x0, rect.y + y0 - sy, (rect.w - x0).max(4.0), h0), pal.selection_fill);
                    if y1 > y0 + h0 {
                        gfx.fill_rect(Rect::new(rect.x, rect.y + y0 + h0 - sy, rect.w, y1 - (y0 + h0)), pal.selection_fill);
                    }
                    if x1 > 0.0 {
                        gfx.fill_rect(Rect::new(rect.x, rect.y + y1 - sy, x1, h1), pal.selection_fill);
                    }
                }
            }

            gfx.draw_text_layout(&layout, rect.x, rect.y - sy, pal.text_primary);

            if self.focused {
                let blink_on = self.steady_caret || (self.last_blink.elapsed().as_millis() / 530) % 2 == 0;
                if blink_on {
                    gfx.fill_rect(
                        Rect::new((rect.x + cx).round(), rect.y + cy - sy + 1.0, 1.5, (ch - 2.0).max(10.0)),
                        pal.text_primary,
                    );
                }
            }
        } else {
            gfx.draw_text_wrapped(&self.text, rect, font, pal.text_primary);
        }
        gfx.pop_clip();
    }

    pub fn on_mouse_down_wrapped(
        &mut self,
        gfx: &Renderer,
        font: FontKey,
        text_rect: Rect,
        x: f32,
        y: f32,
        mods: Modifiers,
    ) {
        self.focused = true;
        self.dragging = true;
        self.last_blink = Instant::now();
        let sy = self.scroll_y;
        let pos = if let Some(layout) = self.get_or_build_wrapped_layout(gfx, font, text_rect.w) {
            let u16 = Renderer::hit_test_layout_pt(&layout, x - text_rect.x, y - text_rect.y + sy);
            utf16_offset_to_byte(&self.text, u16)
        } else {
            self.text.len()
        };
        if mods.shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.clamp_cursor(self.cursor));
            }
            self.cursor = pos;
        } else {
            self.anchor = Some(pos);
            self.cursor = pos;
        }
    }

    pub fn on_mouse_move_wrapped(
        &mut self,
        gfx: &Renderer,
        font: FontKey,
        text_rect: Rect,
        x: f32,
        y: f32,
    ) {
        if !self.dragging {
            return;
        }
        let sy = self.scroll_y;
        if let Some(layout) = self.get_or_build_wrapped_layout(gfx, font, text_rect.w) {
            let u16 = Renderer::hit_test_layout_pt(&layout, x - text_rect.x, y - text_rect.y + sy);
            self.cursor = utf16_offset_to_byte(&self.text, u16);
        }
    }

    fn draw_caret(&self, gfx: &Renderer, rect: Rect, x: f32, font: FontKey, caret_color: Color) {
        let blink_on = self.steady_caret || (self.last_blink.elapsed().as_millis() / 530) % 2 == 0;
        if blink_on {
            let ch = font_caret_height(font).min((rect.h - 4.0).max(10.0));
            let cy = rect.y + (rect.h - ch) * 0.5;
            gfx.fill_rect(Rect::new(x.round(), cy, 1.5, ch), caret_color);
        }
    }
}

fn font_caret_height(font: FontKey) -> f32 {
    match font {
        FontKey::Ui14Semi => 20.0,
        FontKey::Ui13 | FontKey::Mono13 => 18.0,
        FontKey::Ui125 | FontKey::Ui125Semi => 17.5,
        FontKey::Ui12 | FontKey::Ui12Medium | FontKey::Mono12 => 17.0,
        FontKey::Ui115 | FontKey::Mono115 => 16.0,
        FontKey::Ui11 | FontKey::Ui105Semi | FontKey::Mono11 => 15.0,
        _ => 17.0,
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
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i = prev_char_boundary(s, i);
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
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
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

#[cfg(test)]
mod tests {
    use super::TextInput;

    #[test]
    fn single_line_insert_replaces_selection_and_strips_linebreaks() {
        let mut input = TextInput::new("");
        input.set_text("C:\\old\\path", true);
        input.insert_str("C:\\Users\\Alice\\\r\nDownloads");
        assert_eq!(input.text, "C:\\Users\\Alice\\Downloads");
        assert!(input.selection_range().is_none());
    }
}
