//! `dps150 tui`: terminal UI for all connected devices, keyboard and mouse.
//!
//! Mouse: click a table row to select a device, the wheel over the table moves the
//! selection; the buttons below the big values switch the output, enter setpoints, load
//! presets and save; "ALL OFF" in the title bar switches every output off.

use std::collections::{HashMap, VecDeque};
use std::io::stdout;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Borders, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table, TableState};
use ratatui::{DefaultTerminal, Frame};

use crate::backend::{Backend, DeviceView};
use crate::device::Preset;

const HIST: usize = 120; // 0.5 s per sample = 60 s
const VOLT: Color = Color::Rgb(47, 230, 255);
const AMP: Color = Color::Rgb(255, 200, 61);
const POW: Color = Color::Rgb(192, 139, 255);
const DIM: Color = Color::Rgb(108, 131, 148);
const OK: Color = Color::Rgb(67, 209, 122);
const BAD: Color = Color::Rgb(255, 90, 79);
const BTN: Color = Color::Rgb(28, 43, 56);

#[derive(Default)]
struct Shared {
    devices: Vec<DeviceView>,
    hist: HashMap<String, VecDeque<(f64, f64)>>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Edit {
    Voltage,
    Current,
}

/// What a key or a click does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Select(usize),
    Next,
    Prev,
    Toggle,
    AllOff,
    Edit(Edit),
    Preset(u8),
    Save,
}

struct App {
    sel: TableState,
    edit: Option<(Edit, String)>,
    msg: Option<(String, bool, Instant)>,
    presets: HashMap<String, Vec<Preset>>,
    /// clickable areas of the last frame
    hits: Vec<(Rect, Action)>,
    /// device table (rows start 2 lines below its top: border + header)
    table_area: Rect,
}

impl App {
    fn new() -> Self {
        Self {
            sel: TableState::default().with_selected(0),
            edit: None,
            msg: None,
            presets: HashMap::new(),
            hits: Vec::new(),
            table_area: Rect::default(),
        }
    }

    fn report(&mut self, r: Result<()>, ok: &str) {
        self.msg = Some(match r {
            Ok(()) => (ok.to_string(), false, Instant::now()),
            Err(e) => (format!("{e:#}"), true, Instant::now()),
        });
    }

    fn hit(&self, col: u16, row: u16) -> Option<Action> {
        let p = Position { x: col, y: row };
        if let Some((_, a)) = self.hits.iter().find(|(r, _)| r.contains(p)) {
            return Some(*a);
        }
        let t = self.table_area;
        if t.contains(p) && row >= t.y + 2 && row < t.bottom().saturating_sub(1) {
            return Some(Action::Select((row - t.y - 2) as usize + self.sel.offset()));
        }
        None
    }

    fn act(&mut self, a: Action, b: &dyn Backend, devs: &[DeviceView]) {
        let cur = self.sel.selected().and_then(|i| devs.get(i));
        match a {
            Action::Select(i) if i < devs.len() => self.sel.select(Some(i)),
            Action::Select(_) => {}
            Action::Next => self.sel.select_next(),
            Action::Prev => self.sel.select_previous(),
            Action::Toggle => {
                if let Some(d) = cur {
                    let on = !d.status.as_ref().is_some_and(|s| s.output);
                    self.report(b.set_output(&d.id, on), if on { "output ON" } else { "output OFF" });
                }
            }
            Action::AllOff => {
                let mut r = Ok(());
                for d in devs {
                    if let Err(e) = b.set_output(&d.id, false) {
                        r = Err(e);
                    }
                }
                self.report(r, "all outputs OFF");
            }
            Action::Edit(e) => {
                if cur.is_some() {
                    self.edit = Some((e, String::new()));
                }
            }
            Action::Preset(n) => {
                if let Some(d) = cur {
                    self.report(b.load_preset(&d.id, n), &format!("preset P{n} loaded"));
                }
            }
            Action::Save => {
                if let Some(d) = cur {
                    self.report(b.save(&d.id), "setpoint and presets saved in the device");
                }
            }
        }
    }
}

/// Polls all devices in the background (status every 250 ms, trend sample every 500 ms).
fn poller(b: Arc<dyn Backend>, shared: Arc<Mutex<Shared>>) {
    let mut next_sample = Instant::now();
    loop {
        let r = b.devices();
        let sample = Instant::now() >= next_sample;
        if sample {
            next_sample += Duration::from_millis(500);
        }
        {
            let mut s = shared.lock().unwrap();
            match r {
                Ok(devs) => {
                    if sample {
                        for d in &devs {
                            if let Some(st) = &d.status {
                                let h = s.hist.entry(d.id.clone()).or_default();
                                h.push_back((st.v_out.unwrap_or(0.0) as f64, st.i_out.unwrap_or(0.0) as f64));
                                if h.len() > HIST {
                                    h.pop_front();
                                }
                            }
                        }
                    }
                    s.devices = devs;
                    s.error = None;
                }
                Err(e) => s.error = Some(format!("{e:#}")),
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn run(b: Arc<dyn Backend>) -> Result<()> {
    let shared = Arc::new(Mutex::new(Shared::default()));
    {
        let (b, s) = (b.clone(), shared.clone());
        std::thread::spawn(move || poller(b, s));
    }
    let mut terminal = ratatui::init();
    let _ = execute!(stdout(), EnableMouseCapture);
    let r = main_loop(&mut terminal, b.as_ref(), &shared);
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    r
}

fn main_loop(term: &mut DefaultTerminal, b: &dyn Backend, shared: &Mutex<Shared>) -> Result<()> {
    let mut app = App::new();
    loop {
        let devs = shared.lock().unwrap().devices.clone();
        if let Some(i) = app.sel.selected()
            && i >= devs.len()
        {
            app.sel.select(Some(devs.len().saturating_sub(1)));
        }
        let cur = app.sel.selected().and_then(|i| devs.get(i)).cloned();
        if let Some(d) = &cur
            && !app.presets.contains_key(&d.id)
            && d.status.is_some()
            && let Ok(p) = b.presets(&d.id)
        {
            app.presets.insert(d.id.clone(), p);
        }
        term.draw(|f| draw(f, &mut app, &devs, shared))?;

        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Mouse(m) => {
                let action = match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        let a = app.hit(m.column, m.row);
                        // a click outside the edit prompt cancels it
                        if app.edit.is_some() && !matches!(a, Some(Action::Edit(_))) {
                            app.edit = None;
                        }
                        a
                    }
                    MouseEventKind::ScrollDown if app.table_area.contains(Position { x: m.column, y: m.row }) => Some(Action::Next),
                    MouseEventKind::ScrollUp if app.table_area.contains(Position { x: m.column, y: m.row }) => Some(Action::Prev),
                    _ => None,
                };
                if let Some(a) = action {
                    app.act(a, b, &devs);
                }
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                // number entry
                if let Some((what, buf)) = &mut app.edit {
                    match k.code {
                        KeyCode::Esc => app.edit = None,
                        KeyCode::Backspace => {
                            buf.pop();
                        }
                        KeyCode::Char(c) if c.is_ascii_digit() || c == '.' || c == ',' => {
                            if buf.len() < 7 {
                                buf.push(if c == ',' { '.' } else { c });
                            }
                        }
                        KeyCode::Enter => {
                            let what = *what;
                            let val = buf.parse::<f32>();
                            app.edit = None;
                            if let Some(d) = &cur {
                                let r = match (what, val) {
                                    (_, Err(_)) => Err(anyhow::anyhow!("not a number")),
                                    (Edit::Voltage, Ok(v)) => b.set_setpoint(&d.id, Some(v), None),
                                    (Edit::Current, Ok(i)) => b.set_setpoint(&d.id, None, Some(i)),
                                };
                                app.report(r, "setpoint changed");
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                    return Ok(());
                }
                let action = match k.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Down | KeyCode::Char('j') => Action::Next,
                    KeyCode::Up | KeyCode::Char('k') => Action::Prev,
                    KeyCode::Char(' ') | KeyCode::Char('o') => Action::Toggle,
                    KeyCode::Char('x') | KeyCode::Char('X') => Action::AllOff,
                    KeyCode::Char('v') => Action::Edit(Edit::Voltage),
                    KeyCode::Char('c') => Action::Edit(Edit::Current),
                    KeyCode::Char('s') => Action::Save,
                    KeyCode::Char('r') => {
                        app.presets.clear();
                        continue;
                    }
                    KeyCode::Char(c @ '1'..='6') => Action::Preset(c as u8 - b'0'),
                    _ => continue,
                };
                app.act(action, b, &devs);
            }
            _ => {}
        }
    }
}

fn fmt(x: Option<f32>, d: usize) -> String {
    x.map_or("--".into(), |x| format!("{x:.d$}"))
}

// ---------------------------------------------------------------- big digits

/// 3x5 pixel glyphs (rows top to bottom, bit 2 = left column).
fn glyph(c: char) -> Option<(usize, [u8; 5])> {
    Some(match c {
        '0' => (3, [7, 5, 5, 5, 7]),
        '1' => (3, [2, 6, 2, 2, 7]),
        '2' => (3, [7, 1, 7, 4, 7]),
        '3' => (3, [7, 1, 7, 1, 7]),
        '4' => (3, [5, 5, 7, 1, 1]),
        '5' => (3, [7, 4, 7, 1, 7]),
        '6' => (3, [7, 4, 7, 5, 7]),
        '7' => (3, [7, 1, 1, 1, 1]),
        '8' => (3, [7, 5, 7, 5, 7]),
        '9' => (3, [7, 5, 7, 1, 7]),
        '-' => (3, [0, 0, 7, 0, 0]),
        'V' => (3, [5, 5, 5, 5, 2]),
        'A' => (3, [2, 5, 7, 5, 5]),
        'W' => (3, [5, 5, 5, 7, 5]),
        ' ' => (2, [0, 0, 0, 0, 0]),
        '.' => (1, [0, 0, 0, 0, 1]),
        _ => return None,
    })
}

/// Big digit size: `Large` = one pixel is 2 columns x 1 line (5 lines high), `Small` =
/// 1 column x half a line (3 lines, half blocks). Both keep the 3:5 glyph proportions, as
/// terminal cells are about twice as high as wide.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Big {
    Large,
    Small,
}

impl Big {
    fn cols(self) -> usize {
        if self == Big::Large { 2 } else { 1 }
    }

    fn lines(self) -> u16 {
        if self == Big::Large { 5 } else { 3 }
    }
}

/// Width in columns of `text` in big digits.
fn big_width(text: &str, size: Big) -> usize {
    let c = size.cols();
    text.chars().filter_map(glyph).map(|(w, _)| (w + 1) * c).sum::<usize>().saturating_sub(c)
}

fn big_lines(text: &str, size: Big, style: Style) -> Vec<Line<'static>> {
    let c = size.cols();
    let glyphs: Vec<(usize, [u8; 5])> = text.chars().filter_map(glyph).collect();
    // one output line from the pixel rows `top` and `bottom` (None = blank)
    let line = |top: usize, bottom: Option<usize>| -> Line<'static> {
        let mut s = String::new();
        for (k, (w, rows)) in glyphs.iter().enumerate() {
            if k > 0 {
                s.extend(std::iter::repeat_n(' ', c));
            }
            for col in 0..*w {
                let bit = 1 << (w - 1 - col);
                let t = rows[top] & bit != 0;
                let b = bottom.is_some_and(|r| rows[r] & bit != 0);
                let ch = match (size, t, b) {
                    (Big::Large, true, _) => '█',
                    (Big::Large, false, _) => ' ',
                    (_, true, true) => '█',
                    (_, true, false) => '▀',
                    (_, false, true) => '▄',
                    (_, false, false) => ' ',
                };
                s.extend(std::iter::repeat_n(ch, c));
            }
        }
        Line::from(Span::styled(s, style))
    };
    match size {
        Big::Large => (0..5).map(|r| line(r, None)).collect(),
        Big::Small => vec![line(0, Some(1)), line(2, Some(3)), line(4, None)],
    }
}

// ---------------------------------------------------------------- drawing

/// Lays out buttons left to right in `area` and records them as click targets.
fn buttons(f: &mut Frame, app: &mut App, area: Rect, items: &[(String, Style, Action)]) {
    let mut x = area.x;
    for (label, style, action) in items {
        let w = label.chars().count() as u16 + 2;
        if x + w > area.right() {
            break;
        }
        let r = Rect { x, y: area.y, width: w, height: 1 };
        f.render_widget(Line::from(Span::styled(format!(" {label} "), *style)), r);
        app.hits.push((r, *action));
        x += w + 1;
    }
}

fn btn() -> Style {
    Style::new().bg(BTN).fg(Color::Rgb(216, 230, 240))
}

fn draw(f: &mut Frame, app: &mut App, devs: &[DeviceView], shared: &Mutex<Shared>) {
    app.hits.clear();
    let [title, table, detail, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(devs.len().max(1) as u16 + 3),
        Constraint::Min(10),
        Constraint::Length(2),
    ])
    .areas(f.area());

    let on = devs.iter().filter(|d| d.status.as_ref().is_some_and(|s| s.output)).count();
    let err = shared.lock().unwrap().error.clone();
    f.render_widget(
        Line::from(vec![
            " DPS-150 ".bold().fg(Color::Black).bg(VOLT),
            format!("  {} device(s), {} output(s) on", devs.len(), on).fg(DIM),
            err.map(|e| format!("   {e}").fg(BAD)).unwrap_or_default(),
        ]),
        title,
    );
    let all_off = " ALL OFF ";
    let r = Rect { x: title.right().saturating_sub(all_off.len() as u16), y: title.y, width: all_off.len() as u16, height: 1 };
    f.render_widget(Span::styled(all_off, Style::new().bg(Color::Rgb(90, 35, 32)).fg(Color::Rgb(255, 176, 170)).bold()), r);
    app.hits.push((r, Action::AllOff));

    // device table
    app.table_area = table;
    let header = Row::new(["#", "Name", "Port", "Out", "Mode", "Vset", "Iset", "Vout", "Iout", "P/W", "Vin", "°C"])
        .style(Style::new().fg(DIM));
    let rows = devs.iter().enumerate().map(|(k, d)| {
        let mut cells: Vec<Cell> = vec![Cell::from(format!("{}", k + 1)), Cell::from(d.name()), Cell::from(d.port.clone())];
        match &d.status {
            Some(s) => {
                cells.push(if s.output { Cell::from("ON").style(Style::new().fg(OK).bold()) } else { Cell::from("off").fg(DIM) });
                let mode_col = match s.mode.as_str() {
                    "CV" => VOLT,
                    "CC" => AMP,
                    _ => DIM,
                };
                cells.push(Cell::from(s.mode.clone()).fg(mode_col));
                cells.push(Cell::from(format!("{:.2}", s.v_set)));
                cells.push(Cell::from(format!("{:.3}", s.i_set)));
                cells.push(Cell::from(fmt(s.v_out, 3)).fg(VOLT));
                cells.push(Cell::from(fmt(s.i_out, 3)).fg(AMP));
                cells.push(Cell::from(fmt(s.p_out, 2)));
                cells.push(Cell::from(fmt(s.v_in, 1)).fg(DIM));
                cells.push(Cell::from(fmt(s.temp_c, 1)).fg(DIM));
            }
            None => cells.push(Cell::from(d.error.clone().unwrap_or_else(|| "no answer".into())).fg(BAD)),
        }
        Row::new(cells)
    });
    let widths = [
        Constraint::Length(2),
        Constraint::Length(12),
        Constraint::Length(13),
        Constraint::Length(4),
        Constraint::Length(4),
        Constraint::Length(6),
        Constraint::Length(6),
        Constraint::Length(7),
        Constraint::Length(6),
        Constraint::Length(7),
        Constraint::Length(5),
        Constraint::Length(5),
    ];
    let block = Block::new().borders(Borders::ALL).border_style(Style::new().fg(DIM)).title(" Devices ");
    if devs.is_empty() {
        f.render_widget(Paragraph::new("  No DPS-150 with the open firmware connected (waiting…)").fg(DIM).block(block), table);
    } else {
        let t = Table::new(rows, widths)
            .header(header)
            .block(block)
            .row_highlight_style(Style::new().bg(Color::Rgb(30, 45, 60)).add_modifier(Modifier::BOLD))
            .highlight_symbol("▶ ");
        f.render_stateful_widget(t, table, &mut app.sel);
    }

    if let Some(d) = app.sel.selected().and_then(|i| devs.get(i)).cloned() {
        draw_detail(f, app, &d, shared, detail);
    }

    // footer: edit prompt or message, then key help
    let [l1, l2] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(footer);
    if let Some((what, buf)) = &app.edit {
        let label = if *what == Edit::Voltage { "voltage [V]" } else { "current limit [A]" };
        f.render_widget(
            Line::from(vec![format!(" New {label}: ").fg(VOLT), format!("{buf}█").bold(), "   Enter: set  Esc: cancel".fg(DIM)]),
            l1,
        );
    } else if let Some((m, is_err, t)) = &app.msg
        && t.elapsed() < Duration::from_secs(6)
    {
        f.render_widget(Line::from(format!(" {m}")).fg(if *is_err { BAD } else { OK }), l1);
    }
    f.render_widget(
        Line::from(" ↑↓ select  Space output on/off  x ALL OFF  v voltage  c current  1-6 load preset  s save  q quit  (mouse: click)")
            .fg(DIM),
        l2,
    );
}

fn draw_detail(f: &mut Frame, app: &mut App, d: &DeviceView, shared: &Mutex<Shared>, area: Rect) {
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(DIM))
        .title(format!(" {}  ·  {} ", d.name(), d.id));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let texts = d.status.as_ref().map(|s| {
        (
            format!("{}V", s.v_out.map_or("--.---".into(), |v| if v < 9.9995 { format!(" {v:.3}") } else { format!("{v:.3}") })),
            format!("{}A", fmt(s.i_out, 3)),
            format!("{}W", s.p_out.map_or("--.--".into(), |p| format!("{p:6.2}"))),
        )
    });
    // large digits if voltage and current fit side by side and the charts keep some room
    let size = match &texts {
        Some((vt, it, _))
            if big_width(vt, Big::Large) + big_width(it, Big::Large) + 8 <= inner.width as usize && inner.height >= 16 =>
        {
            Big::Large
        }
        _ => Big::Small,
    };
    let [big, info, btns, _, charts] = Layout::vertical([
        Constraint::Length(size.lines()),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(4),
    ])
    .areas(inner);

    // big output voltage and current, power and setpoints beside them
    if let (Some(s), Some((vt, it, pt))) = (&d.status, &texts) {
        // voltage and current in `size`; power as well if there is room (else smaller or
        // only in the info line)
        let gap = 4 * size.cols() as u16;
        let draw_big = |f: &mut Frame, x: u16, text: &str, col: Color, sz: Big| {
            let w = big_width(text, sz) as u16;
            let y = big.y + (size.lines() - sz.lines()); // a smaller power value sits on the baseline
            f.render_widget(Paragraph::new(big_lines(text, sz, Style::new().fg(col).bold())), Rect { x, y, width: w, height: sz.lines() });
            x + w + gap
        };
        let mut x = draw_big(f, big.x + 1, vt, VOLT, size);
        x = draw_big(f, x, it, AMP, size);
        // power: same size if it fits, else small digits, else only in the info line
        if let Some(sz) = [size, Big::Small].into_iter().find(|&sz| x + big_width(pt, sz) as u16 <= big.right()) {
            draw_big(f, x, pt, POW, sz);
        }
        let mode_col = match s.mode.as_str() {
            "CV" => VOLT,
            "CC" => AMP,
            _ => DIM,
        };
        f.render_widget(
            Line::from(vec![
                " set ".fg(DIM),
                format!("{:.2} V", s.v_set).fg(VOLT),
                " / ".fg(DIM),
                format!("{:.3} A", s.i_set).fg(AMP),
                "   mode ".fg(DIM),
                Span::styled(s.mode.clone(), Style::new().fg(mode_col).bold()),
                "   P ".fg(DIM),
                format!("{} W", fmt(s.p_out, 2)).fg(POW),
                format!("   in {} V   {} °C", fmt(s.v_in, 1), fmt(s.temp_c, 1)).fg(DIM),
            ]),
            info,
        );

        // buttons
        let out = if s.output {
            ("OUTPUT ON".to_string(), Style::new().bg(Color::Rgb(26, 84, 49)).fg(OK).bold(), Action::Toggle)
        } else {
            ("OUTPUT OFF".to_string(), btn().bold(), Action::Toggle)
        };
        let mut items = vec![
            out,
            (format!("V {:.2}", s.v_set), btn().fg(VOLT), Action::Edit(Edit::Voltage)),
            (format!("A {:.3}", s.i_set), btn().fg(AMP), Action::Edit(Edit::Current)),
        ];
        let presets = app.presets.get(&d.id).cloned().unwrap_or_default();
        for (k, p) in presets.iter().enumerate() {
            items.push((format!("P{} {:.1}V/{:.2}A", k + 1, p.voltage, p.current), btn(), Action::Preset(k as u8 + 1)));
        }
        items.push(("SAVE".into(), btn().fg(DIM), Action::Save));
        // drop the preset values if the row is too narrow
        let total: usize = items.iter().map(|i| i.0.chars().count() + 3).sum();
        if total > btns.width as usize {
            for (k, it) in items.iter_mut().enumerate().skip(3).take(presets.len()) {
                it.0 = format!("P{}", k - 2);
            }
        }
        buttons(f, app, btns, &items);
    } else {
        f.render_widget(Line::from(format!(" {}", d.error.as_deref().unwrap_or("no answer"))).fg(BAD), info);
    }

    // trends: voltage and current side by side
    let hist: Vec<(f64, f64)> = shared.lock().unwrap().hist.get(&d.id).map(|h| h.iter().copied().collect()).unwrap_or_default();
    let n = hist.len();
    let pts = |sel: fn(&(f64, f64)) -> f64| -> Vec<(f64, f64)> {
        hist.iter().enumerate().map(|(k, h)| (-((n - 1 - k) as f64) * 0.5, sel(h))).collect()
    };
    let v = pts(|h| h.0);
    let i = pts(|h| h.1);
    let nice = |m: f64| [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0].into_iter().find(|&s| m <= s).unwrap_or(50.0);
    let vmax = nice(v.iter().map(|p| p.1).fold(0.0, f64::max));
    let imax = nice(i.iter().map(|p| p.1).fold(0.0, f64::max));
    let [cv, ci] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(charts);
    for (area, data, max, col, unit) in [(cv, &v, vmax, VOLT, "V"), (ci, &i, imax, AMP, "A")] {
        let ds = Dataset::default().marker(Marker::Braille).graph_type(GraphType::Line).style(Style::new().fg(col)).data(data);
        let chart = Chart::new(vec![ds])
            .x_axis(Axis::default().bounds([-60.0, 0.0]).labels(["-60s", "0"]).style(Style::new().fg(DIM)))
            .y_axis(Axis::default().bounds([0.0, max]).labels(["0".to_string(), format!("{max}{unit}")]).style(Style::new().fg(DIM)));
        f.render_widget(chart, area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Status;
    use ratatui::backend::TestBackend;

    fn devices() -> Vec<DeviceView> {
        let st = |on: bool, v: f32, i: f32| Status {
            v_set: v,
            i_set: 1.0,
            output: on,
            mode: if on { "CV".into() } else { "OFF".into() },
            v_out: Some(if on { v } else { 0.01 }),
            i_out: Some(if on { i } else { 0.0 }),
            p_out: Some(if on { v * i } else { 0.0 }),
            v_in: Some(20.1),
            temp_c: Some(27.3),
        };
        vec![
            DeviceView { id: "0195210E7478000005103704".into(), port: "/dev/ttyACM0".into(), alias: Some("bench".into()), status: Some(st(true, 12.0, 0.512)), error: None, version: None },
            DeviceView { id: "0195210E7478000005109999".into(), port: "/dev/ttyACM1".into(), alias: None, status: Some(st(false, 5.0, 0.0)), error: None, version: None },
        ]
    }

    fn render(width: u16) -> (String, App) {
        let devs = devices();
        let mut shared = Shared { devices: devs.clone(), ..Default::default() };
        shared.hist.insert(devs[0].id.clone(), (0..80).map(|k| (11.5 + (k as f64 / 80.0) * 0.5, 0.4 + (k as f64 / 160.0))).collect());
        let shared = Mutex::new(shared);
        let mut app = App::new();
        app.presets.insert(devs[0].id.clone(), vec![Preset { voltage: 5.0, current: 1.0 }; 6]);
        let mut term = ratatui::Terminal::new(TestBackend::new(width, 32)).unwrap();
        term.draw(|f| draw(f, &mut app, &devs, &shared)).unwrap();
        let buf = term.backend().buffer().clone();
        let text = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n")
            .collect();
        (text, app)
    }

    /// `cargo test -p dps-host tui -- --nocapture` shows the screens.
    #[test]
    fn renders_and_hits() {
        for w in [130, 80] {
            let (text, app) = render(w);
            println!("{text}");
            assert!(text.contains("bench") && text.contains("ALL OFF") && text.contains("OUTPUT ON"));
            // the second table row selects device 2, the title bar end is ALL OFF
            assert_eq!(app.hit(5, 4), Some(Action::Select(1)));
            assert_eq!(app.hit(5, 5), None); // table border
            assert_eq!(app.hit(w - 2, 0), Some(Action::AllOff));
            assert!(app.hits.iter().any(|(_, a)| *a == Action::Preset(6)));
        }
    }

    #[test]
    fn big_digits() {
        assert_eq!(big_lines("1.5V", Big::Small, Style::new()).len(), 3);
        assert_eq!(big_lines("1.5V", Big::Large, Style::new()).len(), 5);
        assert_eq!(big_width("1.5V", Big::Small), 3 + 1 + 1 + 1 + 3 + 1 + 3);
        assert_eq!(big_width("1.5V", Big::Large), 2 * big_width("1.5V", Big::Small));
    }
}
