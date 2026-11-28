// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/tui/r3bl_engine.rs
// created: 2026-11-28

//! Pure Safe-Rust `r3bl_tui` / `ratatui-image` / `tui-realm` / `iocraft` engine layer
//! providing `winit`-style `KeyEventKind::Press` input gating, `FlexBox` layout solver,
//! `PixelCharBuffer` off-screen compositor, mouse hover hit-testing (`HoverHitMap`),
//! declarative `RealmFocusTree`, and ASCII-safe `--plain` / `TestBackend` bridges.

#![deny(unsafe_code)]

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

/// Sanitize common Unicode UI glyphs into strict 7-bit ASCII representations.
pub fn sanitize_ui_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{2714}' | '\u{2713}' => out.push_str("[OK]"),
            '\u{25CF}' => out.push_str("[*]"),
            '\u{25CB}' => out.push_str("[ ]"),
            '\u{25D0}' => out.push_str("[~]"),
            '\u{2502}' => out.push('|'),
            '\u{2500}' => out.push('-'),
            '\u{25B6}' => out.push('>'),
            '\u{25B2}' => out.push('^'),
            '\u{25BC}' => out.push('v'),
            '\u{2514}' => out.push('`'),
            '\u{251C}' => out.push('|'),
            '\u{2588}' => out.push('#'),
            '\u{26A1}' => out.push('*'),
            '\u{2014}' => out.push_str("--"),
            '\u{2013}' => out.push('-'),
            '\u{00B5}' | '\u{03BC}' => out.push('u'),
            c if c.is_ascii() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Decision returned by `WinitInputGate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputGateDecision {
    AcceptPress,
    AcceptNavRepeat,
    RejectReleaseOrBounce,
}

/// `winit`-style key and pointer gate eliminating Windows `crossterm` duplicate keystrokes.
#[derive(Debug, Clone)]
pub struct WinitInputGate {
    pub press_only_for_text: bool,
    pub allow_nav_repeat: bool,
    pub accepted_presses: u64,
    pub rejected_events: u64,
    pub last_modifiers: KeyModifiers,
}

impl Default for WinitInputGate {
    fn default() -> Self {
        Self {
            press_only_for_text: true,
            allow_nav_repeat: true,
            accepted_presses: 0,
            rejected_events: 0,
            last_modifiers: KeyModifiers::NONE,
        }
    }
}

impl WinitInputGate {
    pub fn evaluate_key(&mut self, key: KeyEvent) -> InputGateDecision {
        self.last_modifiers = key.modifiers;
        match key.kind {
            KeyEventKind::Press => {
                self.accepted_presses = self.accepted_presses.saturating_add(1);
                InputGateDecision::AcceptPress
            }
            KeyEventKind::Repeat if self.allow_nav_repeat && Self::is_nav_or_erase_key(key.code) => {
                self.accepted_presses = self.accepted_presses.saturating_add(1);
                InputGateDecision::AcceptNavRepeat
            }
            KeyEventKind::Repeat if !self.press_only_for_text => {
                self.accepted_presses = self.accepted_presses.saturating_add(1);
                InputGateDecision::AcceptPress
            }
            KeyEventKind::Repeat | KeyEventKind::Release => {
                self.rejected_events = self.rejected_events.saturating_add(1);
                InputGateDecision::RejectReleaseOrBounce
            }
        }
    }

    pub fn is_nav_or_erase_key(code: KeyCode) -> bool {
        matches!(
            code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::Backspace
                | KeyCode::Delete
        )
    }
}

/// Registered interactive bounding box for mouse hover & click routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverRegion {
    pub id: String,
    pub label: String,
    pub rect: Rect,
}

/// Tracks hovered widgets/regions in screen space across TUI surfaces.
#[derive(Debug, Clone, Default)]
pub struct HoverHitMap {
    pub regions: Vec<HoverRegion>,
    pub active_id: Option<String>,
    pub active_label: Option<String>,
    pub pointer_pos: Option<(u16, u16)>,
}

impl HoverHitMap {
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn register(&mut self, id: impl Into<String>, label: impl Into<String>, rect: Rect) {
        self.regions.push(HoverRegion {
            id: id.into(),
            label: label.into(),
            rect,
        });
    }

    pub fn hit_test(&mut self, col: u16, row: u16) -> Option<&HoverRegion> {
        self.pointer_pos = Some((col, row));
        let found_idx = self.regions.iter().rposition(|r| {
            col >= r.rect.x
                && col < r.rect.x.saturating_add(r.rect.width)
                && row >= r.rect.y
                && row < r.rect.y.saturating_add(r.rect.height)
        });
        if let Some(idx) = found_idx {
            self.active_id = Some(self.regions[idx].id.clone());
            self.active_label = Some(self.regions[idx].label.clone());
            self.regions.get(idx)
        } else {
            self.active_id = None;
            self.active_label = None;
            None
        }
    }

    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Option<&HoverRegion> {
        match mouse.kind {
            MouseEventKind::Moved
            | MouseEventKind::Down(_)
            | MouseEventKind::Up(_)
            | MouseEventKind::Drag(_) => self.hit_test(mouse.column, mouse.row),
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.hit_test(mouse.column, mouse.row)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexConstraint {
    Fixed(u16),
    Percent(u16),
    Fill(u16),
}

/// Lightweight `r3bl_tui` FlexBox solver emitting non-overlapping `Rect` slices.
#[derive(Debug, Clone)]
pub struct FlexBox {
    pub direction: FlexDirection,
    pub gap: u16,
    pub constraints: Vec<FlexConstraint>,
}

impl FlexBox {
    pub fn new(direction: FlexDirection, constraints: Vec<FlexConstraint>) -> Self {
        Self {
            direction,
            gap: 0,
            constraints,
        }
    }

    pub fn with_gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    pub fn split(&self, area: Rect) -> Vec<Rect> {
        if self.constraints.is_empty() {
            return Vec::new();
        }
        let total_axis = match self.direction {
            FlexDirection::Row => area.width,
            FlexDirection::Column => area.height,
        };
        let total_gap = self
            .gap
            .saturating_mul(self.constraints.len().saturating_sub(1) as u16);
        let available = total_axis.saturating_sub(total_gap);

        let mut sizes = vec![0u16; self.constraints.len()];
        let mut consumed = 0u16;
        let mut fill_weight_sum = 0u32;

        for (i, c) in self.constraints.iter().enumerate() {
            match *c {
                FlexConstraint::Fixed(v) => {
                    let s = v.min(available.saturating_sub(consumed));
                    sizes[i] = s;
                    consumed = consumed.saturating_add(s);
                }
                FlexConstraint::Percent(pct) => {
                    let target = ((u32::from(available) * u32::from(pct.min(100))) / 100) as u16;
                    let s = target.min(available.saturating_sub(consumed));
                    sizes[i] = s;
                    consumed = consumed.saturating_add(s);
                }
                FlexConstraint::Fill(weight) => {
                    fill_weight_sum = fill_weight_sum.saturating_add(u32::from(weight.max(1)));
                }
            }
        }

        let rem = available.saturating_sub(consumed);
        if fill_weight_sum > 0 && rem > 0 {
            let mut distributed = 0u16;
            let mut last_fill_idx = None;
            for (i, c) in self.constraints.iter().enumerate() {
                if let FlexConstraint::Fill(weight) = *c {
                    let share = ((u32::from(rem) * u32::from(weight.max(1))) / fill_weight_sum) as u16;
                    sizes[i] = share;
                    distributed = distributed.saturating_add(share);
                    last_fill_idx = Some(i);
                }
            }
            if let Some(last) = last_fill_idx
                && distributed < rem
            {
                sizes[last] = sizes[last].saturating_add(rem - distributed);
            }
        }

        let mut rects = Vec::with_capacity(self.constraints.len());
        let mut cursor = match self.direction {
            FlexDirection::Row => area.x,
            FlexDirection::Column => area.y,
        };
        for (i, s) in sizes.into_iter().enumerate() {
            let rect = match self.direction {
                FlexDirection::Row => Rect::new(cursor, area.y, s, area.height),
                FlexDirection::Column => Rect::new(area.x, cursor, area.width, s),
            };
            rects.push(rect);
            cursor = cursor.saturating_add(s);
            if i + 1 < self.constraints.len() {
                cursor = cursor.saturating_add(self.gap);
            }
        }
        rects
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelCell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
}

impl Default for PixelCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Color::Reset,
            bg: Color::Reset,
            bold: false,
        }
    }
}

/// Off-screen `r3bl_tui`-style pixel char compositor for headless snapshots & `--plain`.
#[derive(Debug, Clone)]
pub struct PixelCharBuffer {
    pub width: u16,
    pub height: u16,
    pub cells: Vec<PixelCell>,
}

impl PixelCharBuffer {
    pub fn new(width: u16, height: u16) -> Self {
        let count = usize::from(width) * usize::from(height);
        Self {
            width,
            height,
            cells: vec![PixelCell::default(); count],
        }
    }

    pub fn write_str(&mut self, x: u16, y: u16, text: &str, fg: Color, bg: Color, bold: bool) {
        if y >= self.height || x >= self.width {
            return;
        }
        let clean = sanitize_ui_ascii(text);
        let row_base = usize::from(y) * usize::from(self.width);
        for (offset, ch) in clean.chars().enumerate() {
            let col = usize::from(x) + offset;
            if col >= usize::from(self.width) {
                break;
            }
            self.cells[row_base + col] = PixelCell { ch, fg, bg, bold };
        }
    }

    pub fn draw_box(&mut self, rect: Rect, title: &str, fg: Color) {
        if rect.width < 2 || rect.height < 2 {
            return;
        }
        let max_x = rect.x.saturating_add(rect.width).saturating_sub(1);
        let max_y = rect.y.saturating_add(rect.height).saturating_sub(1);
        self.write_str(rect.x, rect.y, "+", fg, Color::Reset, false);
        self.write_str(max_x, rect.y, "+", fg, Color::Reset, false);
        self.write_str(rect.x, max_y, "+", fg, Color::Reset, false);
        self.write_str(max_x, max_y, "+", fg, Color::Reset, false);
        for col in (rect.x + 1)..max_x {
            self.write_str(col, rect.y, "-", fg, Color::Reset, false);
            self.write_str(col, max_y, "-", fg, Color::Reset, false);
        }
        for row in (rect.y + 1)..max_y {
            self.write_str(rect.x, row, "|", fg, Color::Reset, false);
            self.write_str(max_x, row, "|", fg, Color::Reset, false);
        }
        if !title.is_empty() && rect.width > 4 {
            let clean = sanitize_ui_ascii(title);
            let max_title = usize::from(rect.width.saturating_sub(4));
            let clipped: String = clean.chars().take(max_title).collect();
            self.write_str(rect.x + 2, rect.y, &format!(" {clipped} "), fg, Color::Reset, true);
        }
    }

    pub fn to_plain_text(&self) -> String {
        let mut lines = Vec::with_capacity(usize::from(self.height));
        let w = usize::from(self.width);
        for row in 0..usize::from(self.height) {
            let start = row * w;
            let end = start + w;
            let raw: String = self.cells[start..end].iter().map(|c| c.ch).collect();
            lines.push(raw.trim_end().to_string());
        }
        lines.join("\n")
    }
}

/// Terminal graphics protocol negotiation inspired by `ratatui-image`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsProtocol {
    PlainAscii,
    HalfBlock,
    Sixel,
    Kitty,
}

impl GraphicsProtocol {
    pub fn detect_from_env() -> Self {
        let term = std::env::var("TERM").unwrap_or_default().to_ascii_lowercase();
        let term_prog = std::env::var("TERM_PROGRAM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if term.contains("kitty") || std::env::var_os("KITTY_WINDOW_ID").is_some() {
            Self::Kitty
        } else if term_prog.contains("wezterm") || term.contains("mlterm") {
            Self::Sixel
        } else if !term.is_empty() && term != "dumb" {
            Self::HalfBlock
        } else {
            Self::PlainAscii
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PlainAscii => "plain-ascii",
            Self::HalfBlock => "half-block",
            Self::Sixel => "sixel",
            Self::Kitty => "kitty",
        }
    }
}

/// Rasterizes compact ASCII bar charts & gauges for `ratatui-image` / `--plain` views.
pub fn render_ascii_gauge(label: &str, pct: f64, width: usize) -> String {
    let clamped = pct.clamp(0.0, 100.0);
    let inner = width.max(10);
    let filled = ((clamped / 100.0) * inner as f64).round() as usize;
    let empty = inner.saturating_sub(filled);
    format!(
        "{:<16} [{}{}] {:>5.1}%",
        sanitize_ui_ascii(label),
        "#".repeat(filled),
        "-".repeat(empty),
        clamped
    )
}

/// Focus ring node for `tui-realm`-style keyboard/mouse focus orchestration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusNode {
    pub id: String,
    pub label: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RealmFocusTree {
    pub nodes: Vec<FocusNode>,
    pub active_index: usize,
}

impl RealmFocusTree {
    pub fn with_nodes(nodes: Vec<(&str, &str)>) -> Self {
        let items = nodes
            .into_iter()
            .map(|(id, label)| FocusNode {
                id: id.to_string(),
                label: label.to_string(),
                enabled: true,
            })
            .collect();
        Self {
            nodes: items,
            active_index: 0,
        }
    }

    pub fn active_id(&self) -> Option<&str> {
        self.nodes.get(self.active_index).map(|n| n.id.as_str())
    }

    pub fn focus_next(&mut self) -> Option<&str> {
        if self.nodes.is_empty() {
            return None;
        }
        for step in 1..=self.nodes.len() {
            let idx = (self.active_index + step) % self.nodes.len();
            if self.nodes[idx].enabled {
                self.active_index = idx;
                break;
            }
        }
        self.active_id()
    }

    pub fn focus_by_id(&mut self, id: &str) -> bool {
        if let Some(pos) = self.nodes.iter().position(|n| n.enabled && n.id == id) {
            self.active_index = pos;
            true
        } else {
            false
        }
    }

    pub fn handle_mouse_focus(&mut self, mouse: MouseEvent, hit_map: &mut HoverHitMap) -> Option<String> {
        if let Some(region) = hit_map.on_mouse(mouse) {
            let region_id = region.id.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.focus_by_id(&region_id);
            }
            return Some(region_id);
        }
        None
    }
}

/// Unified surface descriptor rendered via `r3bl_engine` into `Frame` or plain ASCII text.
#[derive(Debug, Clone)]
pub struct R3blSurfaceDocument {
    pub title: String,
    pub subtitle: String,
    pub protocol: GraphicsProtocol,
    pub hovered_region: Option<String>,
    pub sections: Vec<(String, Vec<String>)>,
    pub footer: String,
}

impl R3blSurfaceDocument {
    pub fn new(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            title: sanitize_ui_ascii(&title.into()),
            subtitle: sanitize_ui_ascii(&subtitle.into()),
            protocol: GraphicsProtocol::detect_from_env(),
            hovered_region: None,
            sections: Vec::new(),
            footer: String::new(),
        }
    }

    pub fn push_section(&mut self, heading: impl Into<String>, rows: Vec<String>) {
        self.sections.push((
            sanitize_ui_ascii(&heading.into()),
            rows.into_iter().map(|r| sanitize_ui_ascii(&r)).collect(),
        ));
    }

    pub fn render_plain(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "=== {} ===\n{} | gfx={} | hover={}\n\n",
            self.title,
            self.subtitle,
            self.protocol.as_str(),
            self.hovered_region.as_deref().unwrap_or("-")
        ));
        for (heading, rows) in &self.sections {
            out.push_str(&format!("[{}]\n", heading));
            for row in rows {
                out.push_str(&format!("  {}\n", row));
            }
            out.push('\n');
        }
        if !self.footer.is_empty() {
            out.push_str(&format!("{}\n", sanitize_ui_ascii(&self.footer)));
        }
        out
    }

    pub fn render_ratatui(&self, frame: &mut Frame) {
        let area = frame.area();
        let chunks = FlexBox::new(
            FlexDirection::Column,
            vec![
                FlexConstraint::Fixed(3),
                FlexConstraint::Fill(1),
                FlexConstraint::Fixed(1),
            ],
        )
        .split(area);

        let header = Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {} ", self.title),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                " {} | gfx={} | hover={}",
                self.subtitle,
                self.protocol.as_str(),
                self.hovered_region.as_deref().unwrap_or("-")
            )),
        ]))
        .block(Block::default().borders(Borders::ALL).title("r3bl_tui"));
        frame.render_widget(header, chunks[0]);

        let mut body_lines: Vec<Line<'static>> = Vec::new();
        for (heading, rows) in &self.sections {
            body_lines.push(Line::from(Span::styled(
                format!("-- {} --", heading),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )));
            for r in rows {
                body_lines.push(Line::from(format!("  {r}")));
            }
        }
        let body = Paragraph::new(body_lines)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title("Surface"));
        frame.render_widget(body, chunks[1]);

        let foot = Paragraph::new(sanitize_ui_ascii(&self.footer))
            .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(foot, chunks[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_winit_input_gate_blocks_release_and_char_repeat() {
        let mut gate = WinitInputGate::default();
        let mut release = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        let mut char_repeat = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        char_repeat.kind = KeyEventKind::Repeat;
        let mut nav_repeat = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        nav_repeat.kind = KeyEventKind::Repeat;

        assert_eq!(
            gate.evaluate_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            InputGateDecision::AcceptPress
        );
        assert_eq!(gate.evaluate_key(release), InputGateDecision::RejectReleaseOrBounce);
        assert_eq!(gate.evaluate_key(char_repeat), InputGateDecision::RejectReleaseOrBounce);
        assert_eq!(gate.evaluate_key(nav_repeat), InputGateDecision::AcceptNavRepeat);
        assert_eq!(gate.accepted_presses, 2);
        assert_eq!(gate.rejected_events, 2);
    }

    #[test]
    fn test_flexbox_hover_hit_map_and_pixel_buffer() {
        let layout = FlexBox::new(
            FlexDirection::Column,
            vec![
                FlexConstraint::Fixed(3),
                FlexConstraint::Fill(1),
                FlexConstraint::Fixed(2),
            ],
        );
        let rects = layout.split(Rect::new(0, 0, 80, 24));
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0].height, 3);
        assert_eq!(rects[1].height, 19);
        assert_eq!(rects[2].height, 2);

        let mut hit = HoverHitMap::default();
        hit.register("header", "Header", rects[0]);
        hit.register("body", "Main Body", rects[1]);
        assert_eq!(hit.hit_test(10, 5).map(|r| r.id.as_str()), Some("body"));

        let mut pix = PixelCharBuffer::new(40, 8);
        pix.draw_box(Rect::new(0, 0, 40, 8), "Panel", Color::Cyan);
        let plain = pix.to_plain_text();
        assert!(plain.contains("Panel"));
        assert!(plain.is_ascii());
    }

    #[test]
    fn test_surface_document_renders_plain_and_ratatui() {
        let mut doc = R3blSurfaceDocument::new("toksi top", "headroom=:8787");
        doc.push_section("Services", vec![render_ascii_gauge("Cache Warmth", 78.5, 10)]);
        doc.footer = "Keys: [q] Quit".to_string();

        let plain = doc.render_plain();
        assert!(plain.is_ascii());
        assert!(plain.contains("Cache Warmth"));

        let mut term = Terminal::new(TestBackend::new(80, 20)).expect("test backend");
        term.draw(|f| doc.render_ratatui(f)).expect("draw");
    }
}
