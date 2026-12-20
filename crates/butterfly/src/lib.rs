pub mod art;

use std::fmt::Write as _;
use std::io::{self, Write};

use art::{Cell, Grid, EMPTY, NIGHT};
use crossterm::{
    cursor::{Hide, Show},
    execute,
    style::ResetColor,
    terminal::{self, DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen},
};

pub const FPS: u64 = 30;

pub struct Screen {
    out: io::Stdout,
    previous: Vec<Cell>,
    size: (u16, u16),
    buffer: String,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        let mut screen = Self {
            out: io::stdout(),
            previous: Vec::new(),
            size: (0, 0),
            buffer: String::new(),
        };
        terminal::enable_raw_mode()?;
        execute!(screen.out, EnterAlternateScreen, Hide, DisableLineWrap)?;
        Ok(screen)
    }

    pub fn aspect() -> f32 {
        terminal::window_size()
            .ok()
            .filter(|s| s.width > 0 && s.height > 0 && s.columns > 0 && s.rows > 0)
            .map(|s| s.height as f32 * s.columns as f32 / (s.width as f32 * s.rows as f32))
            .filter(|ratio| (1.0..=3.0).contains(ratio))
            .unwrap_or(2.0)
    }

    pub fn invalidate(&mut self) {
        self.previous.clear();
    }

    pub fn draw(&mut self, size: (u16, u16), grid: &Grid, cells: Vec<Cell>) -> io::Result<()> {
        let buf = &mut self.buffer;
        buf.clear();
        buf.push_str("\x1b[?2026h\x1b[0m\x1b[48;2;9;10;15m");
        let prefix = buf.len();
        if size != self.size || self.previous.len() != cells.len() {
            buf.push_str("\x1b[2J");
            self.previous = vec![EMPTY; cells.len()];
            self.size = size;
        }
        let mut fg = None;
        let mut bg = NIGHT;
        for (y, row) in cells.chunks(grid.width).enumerate() {
            let mut adjacent = false;
            for (x, cell) in row.iter().enumerate() {
                if cell.ch == '\0' || *cell == self.previous[y * grid.width + x] {
                    adjacent = false;
                    continue;
                }
                if !adjacent {
                    write!(buf, "\x1b[{};{}H", grid.top + y + 1, grid.left + x + 1).unwrap();
                }
                if cell.ch != ' ' && fg != Some(cell.fg) {
                    let [r, g, b] = cell.fg;
                    write!(buf, "\x1b[38;2;{r};{g};{b}m").unwrap();
                    fg = Some(cell.fg);
                }
                if bg != cell.bg {
                    let [r, g, b] = cell.bg;
                    write!(buf, "\x1b[48;2;{r};{g};{b}m").unwrap();
                    bg = cell.bg;
                }
                buf.push(cell.ch);
                adjacent = true;
            }
        }
        if buf.len() == prefix {
            return Ok(());
        }
        buf.push_str("\x1b[?2026l");
        self.out.write_all(buf.as_bytes())?;
        self.out.flush()?;
        self.previous = cells;
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            self.out,
            ResetColor,
            EnableLineWrap,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}
