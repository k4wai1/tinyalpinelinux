// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared full-screen TUI helpers built on `ratatui` + `crossterm`.
//!
//! Every TinyAlpine binary enters the interactive UI through
//! [`TerminalGuard::enter`]. The guard enables raw mode and the alternate
//! screen and restores both from its [`Drop`] implementation. Because the
//! release profile uses `panic = "abort"` (so `Drop` does not run on a panic)
//! `enter` also installs a panic hook that restores the terminal before the
//! process aborts.
//!
//! The module is included from each binary with `#[path = "../tui.rs"]`, the
//! same way the `apk` modules are shared, so no library target is required.

use std::io::{self, Stdout};
use std::panic;
use std::sync::Once;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};

/// Crossterm-backed terminal used by every TUI.
pub type Tui = Terminal<CrosstermBackend<Stdout>>;

static PANIC_HOOK: Once = Once::new();

fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
    });
}

/// Owns an alternate-screen terminal and restores it on drop.
pub struct TerminalGuard {
    terminal: Tui,
}

impl TerminalGuard {
    /// Switch the terminal to raw + alternate screen mode.
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        let terminal = match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => terminal,
            Err(error) => {
                restore();
                return Err(error);
            }
        };
        Ok(Self { terminal })
    }

    /// Borrow the terminal for drawing.
    pub fn terminal(&mut self) -> &mut Tui {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

/// Poll for one terminal event, returning `None` when `timeout` elapses.
///
/// This is what keeps every TUI non-blocking: the event loop draws, waits at
/// most `timeout` for a key, then refreshes its data.
pub fn poll_event(timeout: Duration) -> io::Result<Option<Event>> {
    if event::poll(timeout)? {
        Ok(Some(event::read()?))
    } else {
        Ok(None)
    }
}

/// Keep only key presses/repeats (ignore focus and mouse noise).
pub fn key_press(event: Event) -> Option<KeyEvent> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => Some(key),
        _ => None,
    }
}

/// Case-insensitive substring match used by the live filters.
pub fn contains_ci(query: &str, text: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    text.to_lowercase().contains(&query.to_lowercase())
}

/// Inline text filter with an editing mode and a caret-style label.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Current query; empty matches everything.
    pub query: String,
    /// True while the user is typing into the filter.
    pub editing: bool,
}

impl Filter {
    /// Start editing the query.
    pub fn start(&mut self) {
        self.editing = true;
    }

    /// Stop editing, keeping the query.
    pub fn stop(&mut self) {
        self.editing = false;
    }

    /// Clear the query and leave editing mode.
    pub fn clear(&mut self) {
        self.query.clear();
        self.editing = false;
    }

    /// True when `text` matches the current query.
    pub fn matches(&self, text: &str) -> bool {
        contains_ci(&self.query, text)
    }

    /// Feed a key while editing. Returns `true` when the query changed.
    pub fn handle(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {
                self.editing = false;
                false
            }
            KeyCode::Backspace => {
                self.query.pop();
                true
            }
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.query.push(ch);
                true
            }
            _ => false,
        }
    }

    /// Title shown in the list border.
    pub fn label(&self) -> String {
        if self.editing {
            format!("filtrar: {}▏", self.query)
        } else if self.query.is_empty() {
            "filtrar (/)".to_string()
        } else {
            format!("filtrar: {}", self.query)
        }
    }
}

/// Move a list selection by `delta`, clamping to the available rows.
pub fn move_selection(state: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let next = match state.selected() {
        None => 0,
        Some(current) => ((current as isize + delta).clamp(0, len as isize - 1)) as usize,
    };
    state.select(Some(next));
}

/// Keep the selection valid after the underlying list changed size.
pub fn ensure_selection(state: &mut ListState, len: usize) {
    if len == 0 {
        state.select(None);
    } else if state.selected().map_or(true, |index| index >= len) {
        state.select(Some(len - 1));
    }
}

/// Rectangle centred in `area`, never larger than `area`.
pub fn popup_area(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// Render a modal confirmation prompt. Callers interpret the keys.
pub fn draw_confirm(frame: &mut Frame, prompt: &str) {
    let area = popup_area(frame.size(), 64, 7);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" confirmar ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));
    let paragraph = Paragraph::new(vec![
        Line::from(prompt),
        Line::from(""),
        Line::from(Span::styled(
            "s / Enter = sí    n / Esc = no",
            Style::default().fg(Color::DarkGray),
        )),
    ])
    .block(block)
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(paragraph, area);
}

/// Render a modal selectable menu and highlight `selected`.
pub fn draw_menu(frame: &mut Frame, title: &str, items: &[&str], selected: usize) {
    let height = items.len().max(1) as u16 + 2;
    let area = popup_area(frame.size(), 44, height);
    frame.render_widget(Clear, area);
    let rows: Vec<ListItem> = items.iter().map(|item| ListItem::new(*item)).collect();
    let mut state = ListState::default();
    state.select(Some(selected.min(items.len().saturating_sub(1))));
    let list = List::new(rows)
        .block(
            Block::default()
                .title(format!(" {title} "))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Yellow)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, area, &mut state);
}

/// Render a small modal form. `fields` holds `(label, value)` pairs and
/// `focus` points at the field being edited.
pub fn draw_form(
    frame: &mut Frame,
    title: &str,
    fields: &[(&str, &str)],
    focus: usize,
    help: &str,
) {
    let height = fields.len() as u16 * 2 + 4;
    let area = popup_area(frame.size(), 64, height);
    frame.render_widget(Clear, area);
    let mut lines: Vec<Line> = Vec::new();
    for (index, (label, value)) in fields.iter().enumerate() {
        let style = if index == focus {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let mut spans = vec![
            Span::styled(format!("{label}: "), style),
            Span::raw((*value).to_string()),
        ];
        if index == focus {
            spans.push(Span::styled("▏", Style::default().fg(Color::Yellow)));
        }
        lines.push(Line::from(spans));
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        help.to_string(),
        Style::default().fg(Color::DarkGray),
    )));
    let block = Block::default()
        .title(format!(" {title} "))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));
    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: false }),
        area,
    );
}

/// Build the bottom help bar from `(key, description)` pairs.
pub fn key_hints(hints: &[(&str, &str)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, (key, label)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}"),
            Style::default().fg(Color::Gray),
        ));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_ci_matches_case_insensitively() {
        assert!(contains_ci("", "anything"));
        assert!(contains_ci("PAQ", "mi-paquete"));
        assert!(contains_ci("net", "Ethernet0"));
        assert!(!contains_ci("zzz", "wlan0"));
    }

    #[test]
    fn filter_edits_and_matches() {
        let mut filter = Filter::default();
        assert!(filter.matches("docker"));
        filter.start();
        assert!(filter.handle(KeyEvent::new(
            KeyCode::Char('d'),
            KeyModifiers::NONE
        )));
        assert!(filter.handle(KeyEvent::new(
            KeyCode::Char('o'),
            KeyModifiers::NONE
        )));
        assert_eq!(filter.query, "do");
        assert!(filter.matches("docker"));
        assert!(!filter.matches("wlan0"));
        filter.handle(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(filter.query, "d");
        filter.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!filter.editing);
        filter.clear();
        assert!(filter.query.is_empty());
    }

    #[test]
    fn selection_moves_and_clamps() {
        let mut state = ListState::default();
        move_selection(&mut state, 0, 1);
        assert_eq!(state.selected(), None);
        move_selection(&mut state, 3, 1);
        assert_eq!(state.selected(), Some(0));
        move_selection(&mut state, 3, 5);
        assert_eq!(state.selected(), Some(2));
        move_selection(&mut state, 3, -9);
        assert_eq!(state.selected(), Some(0));
        state.select(Some(2));
        ensure_selection(&mut state, 1);
        assert_eq!(state.selected(), Some(0));
        ensure_selection(&mut state, 0);
        assert_eq!(state.selected(), None);
    }

    #[test]
    fn popup_area_is_centred_and_clamped() {
        let area = Rect::new(0, 0, 80, 24);
        let popup = popup_area(area, 40, 10);
        assert_eq!(popup.width, 40);
        assert_eq!(popup.height, 10);
        assert_eq!(popup.x, 20);
        assert_eq!(popup.y, 7);
        let tiny = popup_area(Rect::new(0, 0, 10, 4), 40, 10);
        assert_eq!(tiny.width, 10);
        assert_eq!(tiny.height, 4);
    }
}
