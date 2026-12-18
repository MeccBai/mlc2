use mlc_examples::Project;
use mlc_syntax::lexer::{self, TokenPack};
use ratatui::{
    Frame,
    crossterm::{
        event::{
            self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind,
            KeyModifiers, MouseButton, MouseEventKind,
        },
        execute,
    },
    layout::{Constraint::*, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListState, Paragraph, Tabs},
};
use std::{io, path::Path};

const ACCENT: Color = Color::Rgb(91, 214, 203);
const MUTED: Color = Color::Rgb(131, 149, 174);
const PANEL: Color = Color::Rgb(27, 36, 51);
const INK: Color = Color::Rgb(16, 23, 34);
const WHITE: Color = Color::Rgb(225, 232, 242);

struct Browser {
    catalog: Vec<(&'static str, &'static str, &'static str)>,
    selected: usize,
    project: Project,
    file: usize,
    list: ListState,
    scroll: (u16, u16),
    page: u16,
    button: Rect,
    sidebar: Rect,
    rows: Vec<Option<usize>>,
    notice: Option<(String, Color)>,
}

impl Browser {
    fn new() -> Self {
        let catalog: Vec<_> = mlc_examples::catalog().collect();
        let mut rows = Vec::new();
        let mut previous = "";
        for (i, (_, category, _)) in catalog.iter().enumerate() {
            if *category != previous {
                rows.push(None);
                previous = category;
            }
            rows.push(Some(i));
        }
        Self {
            project: mlc_examples::project(catalog[0].0).unwrap(),
            catalog,
            rows,
            selected: 0,
            file: 0,
            list: ListState::default(),
            scroll: (0, 0),
            page: 1,
            button: Rect::default(),
            sidebar: Rect::default(),
            notice: None,
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.catalog.len() - 1);
        self.project = mlc_examples::project(self.catalog[self.selected].0).unwrap();
        self.file = 0;
        self.scroll = (0, 0);
        self.notice = None;
    }
    fn tab(&mut self, delta: isize) {
        self.file =
            (self.file as isize + delta).rem_euclid(self.project.files.len() as isize) as usize;
        self.scroll = (0, 0);
    }
    fn generate(&mut self) {
        let name = self.project.name;
        self.notice = Some(match super::generate(&self.project, Path::new(name)) {
            Ok(()) => (
                format!("Created ./{name}   cd {name}  ·  {}", self.project.command),
                ACCENT,
            ),
            Err(e) => (e, Color::LightRed),
        });
    }
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc | KeyCode::Char('q' | 'Q') => return false,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return false;
                }
                KeyCode::Up => self.select(self.selected.saturating_sub(1)),
                KeyCode::Down => self.select(self.selected + 1),
                KeyCode::Home => self.select(0),
                KeyCode::End => self.select(self.catalog.len() - 1),
                KeyCode::Tab => self.tab(1),
                KeyCode::BackTab => self.tab(-1),
                KeyCode::PageDown => self.scroll.0 = self.scroll.0.saturating_add(self.page),
                KeyCode::PageUp => self.scroll.0 = self.scroll.0.saturating_sub(self.page),
                KeyCode::Left => self.scroll.1 = self.scroll.1.saturating_sub(8),
                KeyCode::Right => self.scroll.1 = self.scroll.1.saturating_add(8),
                KeyCode::Char('g' | 'G') if key.kind == KeyEventKind::Press => self.generate(),
                _ => {}
            },
            Event::Mouse(m) => {
                let pos = (m.column, m.row).into();
                let left = self.sidebar.contains(pos);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) if self.button.contains(pos) => {
                        self.generate()
                    }
                    MouseEventKind::Down(MouseButton::Left) if left => {
                        let row = self.list.offset() + usize::from(m.row - self.sidebar.y);
                        if let Some(&Some(i)) = self.rows.get(row) {
                            self.select(i)
                        }
                    }
                    MouseEventKind::ScrollDown if left => self.select(self.selected + 1),
                    MouseEventKind::ScrollUp if left => {
                        self.select(self.selected.saturating_sub(1))
                    }
                    MouseEventKind::ScrollDown => self.scroll.0 = self.scroll.0.saturating_add(3),
                    MouseEventKind::ScrollUp => self.scroll.0 = self.scroll.0.saturating_sub(3),
                    _ => {}
                }
            }
            _ => {}
        }
        true
    }
    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        f.render_widget(Block::new().bg(INK).fg(WHITE), area);
        if area.width < 48 || area.height < 10 {
            self.button = Rect::default();
            self.sidebar = Rect::default();
            f.render_widget(
                Paragraph::new("Resize to 48 x 10 or larger · Q quit").fg(ACCENT),
                area,
            );
            return;
        }
        let [header, main, status, footer] =
            Layout::vertical([Length(1), Min(5), Length(1), Length(1)]).areas(area);
        let [left, right] =
            Layout::horizontal([Length((area.width / 3).clamp(18, 27)), Min(1)]).areas(main);
        let [tabs, code] = Layout::vertical([Length(1), Min(1)]).areas(right);
        let [button, help] = Layout::horizontal([Length(22), Min(1)]).areas(footer);
        self.button = button;
        f.render_widget(
            Line::from(vec![
                " MLC ".bg(ACCENT).fg(INK).bold(),
                "  Examples   ".bold(),
                format!(
                    "{:02} / {}    {}",
                    self.selected + 1,
                    self.catalog.len(),
                    self.project.name
                )
                .fg(ACCENT),
            ])
            .bg(PANEL),
            header,
        );
        let block = Block::new()
            .borders(Borders::RIGHT)
            .border_style(MUTED)
            .bg(PANEL);
        self.sidebar = block.inner(left);
        let items = self.rows.iter().enumerate().map(|(row, i)| match i {
            Some(n) => Line::from(format!("   {}", self.catalog[*n].0)),
            None => Line::from(format!(" {}", self.catalog[self.rows[row + 1].unwrap()].1))
                .fg(ACCENT)
                .bold(),
        });
        self.list
            .select(self.rows.iter().position(|i| *i == Some(self.selected)));
        f.render_stateful_widget(
            List::new(items)
                .block(block)
                .highlight_style(Style::new().bg(ACCENT).fg(INK).bold()),
            left,
            &mut self.list,
        );
        let (name, source) = &self.project.files[self.file];
        let required = self
            .project
            .files
            .iter()
            .map(|(path, _)| path.len() + 3)
            .sum::<usize>();
        if required > usize::from(tabs.width) {
            f.render_widget(
                Line::from(format!(
                    " {name}   {}/{}",
                    self.file + 1,
                    self.project.files.len()
                ))
                .fg(ACCENT)
                .bg(PANEL),
                tabs,
            );
        } else {
            f.render_widget(
                Tabs::new(self.project.files.iter().map(|(name, _)| *name))
                    .select(self.file)
                    .divider(" ")
                    .style(Style::new().fg(MUTED).bg(PANEL))
                    .highlight_style(Style::new().fg(ACCENT).bg(INK).bold()),
                tabs,
            );
        }
        let text = highlight(source, name.ends_with(".mml"));
        self.page = code.height.saturating_sub(1).max(1);
        self.scroll.0 = self
            .scroll
            .0
            .min(text.height().saturating_sub(code.height as usize) as u16);
        self.scroll.1 = self
            .scroll
            .1
            .min(text.width().saturating_sub(code.width as usize) as u16);
        f.render_widget(Paragraph::new(text).scroll(self.scroll), code);
        let (message, color) = self
            .notice
            .clone()
            .unwrap_or_else(|| (self.catalog[self.selected].2.to_owned(), MUTED));
        f.render_widget(
            Line::from(format!(" {message}")).fg(color).bg(PANEL),
            status,
        );
        f.render_widget(
            Line::from(" G  Generate project  ")
                .bold()
                .fg(INK)
                .bg(ACCENT),
            button,
        );
        let keys = if help.width >= 58 {
            " ↑↓ Select  Tab File  PgUp/Dn Scroll  ←→ Pan  Q Quit"
        } else {
            " ↑↓ Select  Tab File  Q Quit"
        };
        f.render_widget(Line::from(keys).fg(WHITE).bg(PANEL), help);
    }
}

fn highlight(source: &str, mml: bool) -> Text<'_> {
    let lines = source
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let mut spans = vec![Span::styled(format!("{:>3}  ", i + 1), MUTED)];
            if !mml {
                if let Some((key, value)) = line.split_once('=') {
                    spans.push(key.fg(ACCENT));
                    spans.push("=".fg(MUTED));
                    spans.push(value.fg(Color::LightGreen));
                } else {
                    spans.push(line.fg(Color::LightBlue));
                }
            } else if let Ok(lexed) = lexer::tokenize(line) {
                let mut start = 0;
                for (tok, span) in lexed.tokens {
                    spans.push(Span::raw(&line[start..span.start]));
                    let color = match tok {
                        TokenPack::KeyWord(_) => Color::LightMagenta,
                        TokenPack::Operator(_) => MUTED,
                        TokenPack::Data { .. } => Color::LightGreen,
                        TokenPack::Ident(s) if s.starts_with(char::is_uppercase) => ACCENT,
                        _ => WHITE,
                    };
                    spans.push(line[span.start..span.end].fg(color));
                    start = span.end;
                }
                spans.push(line[start..].fg(MUTED));
            } else {
                spans.push(Span::raw(line));
            }
            Line::from(spans)
        })
        .collect::<Vec<_>>();
    Text::from(lines)
}

pub fn browse() -> io::Result<()> {
    let mut terminal = ratatui::try_init()?;
    let result = (|| {
        execute!(io::stdout(), EnableMouseCapture)?;
        let mut browser = Browser::new();
        loop {
            terminal.draw(|frame| browser.draw(frame))?;
            let input = loop {
                let input = event::read()?;
                if !matches!(input,Event::Mouse(m) if matches!(m.kind,MouseEventKind::Moved|MouseEventKind::Drag(_)|MouseEventKind::Up(_)))
                {
                    break input;
                }
            };
            if !browser.event(input) {
                return Ok(());
            }
        }
    })();
    let mouse = execute!(io::stdout(), DisableMouseCapture);
    let restore = ratatui::try_restore();
    result.and(mouse).and(restore)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyEvent};

    fn press(ui: &mut Browser, key: KeyCode) -> bool {
        ui.event(Event::Key(KeyEvent::new(key, KeyModifiers::NONE)))
    }

    #[test]
    fn navigation_preview_and_file_switching() {
        let mut browser = Browser::new();
        let mut terminal = Terminal::new(TestBackend::new(100, 23)).unwrap();
        let mut render = |ui: &mut Browser| {
            terminal.draw(|frame| ui.draw(frame)).unwrap();
            let buf = terminal.backend().buffer();
            (0..23)
                .map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let first = render(&mut browser);
        assert!(
            first.contains("hello-world") && first.contains("Generate project"),
            "{first}"
        );
        press(&mut browser, KeyCode::Down);
        assert_eq!(browser.project.name, "variables");
        press(&mut browser, KeyCode::End);
        let last = render(&mut browser);
        assert!(
            last.contains("inject names::derive") && last.contains("names.mml"),
            "{last}"
        );
        press(&mut browser, KeyCode::Tab);
        let provider = render(&mut browser);
        assert!(provider.contains("export driver func derive"), "{provider}");
        press(&mut browser, KeyCode::PageDown);
        render(&mut browser);
        assert!(browser.scroll.0 > 0);
        press(&mut browser, KeyCode::Tab);
        assert!(render(&mut browser).contains("[Project]"));
        press(&mut browser, KeyCode::Tab);
        assert_eq!(browser.file, 0);
        assert!(!press(&mut browser, KeyCode::Char('q')));
    }

    #[test]
    fn every_source_renders_in_a_narrow_terminal() {
        let mut browser = Browser::new();
        let mut terminal = Terminal::new(TestBackend::new(54, 12)).unwrap();
        for index in 0..browser.catalog.len() {
            browser.select(index);
            for file in 0..browser.project.files.len() {
                browser.file = file;
                terminal.draw(|frame| browser.draw(frame)).unwrap();
            }
        }
    }
}
