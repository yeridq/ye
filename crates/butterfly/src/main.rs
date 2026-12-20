use std::env;
use std::io::{self, IsTerminal};
use std::time::{Duration, Instant};

use butterfly::art::{self, Grid, Mode, FRAMES};
use butterfly::{Screen, FPS};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};

fn play(data: &[u8], mut mode: Mode, once: bool) -> io::Result<()> {
    let mut screen = Screen::open()?;
    let mut start = Instant::now();
    let mut offset = 0;
    let mut paused = false;
    let mut dirty = true;
    let mut last = 0;
    loop {
        let ticks = (start.elapsed().as_nanos() * FPS as u128 / 1_000_000_000) as u64;
        let index = offset + if paused { 0 } else { ticks as usize };
        if once && index >= FRAMES {
            return Ok(());
        }
        let frame = art::playback_frame(index);
        if dirty || frame != last {
            let size = terminal::size()?;
            let grid = Grid::fit(size.0, size.1, Screen::aspect());
            screen.draw(size, &grid, grid.render(data, frame, mode))?;
            last = frame;
            dirty = false;
        }
        let deadline = Duration::from_nanos((ticks + 1) * 1_000_000_000 / FPS);
        let timeout = if paused {
            Duration::from_millis(250)
        } else {
            deadline.saturating_sub(start.elapsed())
        };
        if !event::poll(timeout)? {
            continue;
        }
        match event::read()? {
            Event::Resize(..) => dirty = true,
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q' | 'Q') => return Ok(()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(())
                    }
                    KeyCode::Char('m' | 'M') => mode = mode.next(),
                    KeyCode::Char(' ') => {
                        offset = index;
                        paused = !paused;
                        start = Instant::now();
                    }
                    KeyCode::Left | KeyCode::Right => {
                        paused = true;
                        let period = if once { FRAMES } else { art::PERIOD };
                        let delta = if key.code == KeyCode::Left {
                            period - 1
                        } else {
                            1
                        };
                        offset = (index + delta) % period;
                    }
                    KeyCode::Char('r' | 'R') => {
                        offset = 0;
                        start = Instant::now();
                    }
                    _ => continue,
                }
                dirty = true;
            }
            _ => {}
        }
    }
}

fn main() -> io::Result<()> {
    let mut mode = if cfg!(windows)
        && env::var_os("WT_SESSION").is_none()
        && env::var_os("TERM_PROGRAM").is_none()
        && env::var_os("TERM").is_none()
    {
        Mode::Blocks
    } else {
        Mode::Dots
    };
    let mut once = false;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--once" => once = true,
            "--dots" => mode = Mode::Dots,
            "--blocks" => mode = Mode::Blocks,
            "--ascii" => mode = Mode::Ascii,
            "-h" | "--help" => {
                println!("butterfly [--once] [--dots | --blocks | --ascii]");
                println!(
                    "Space  pause/resume    Left/Right  step    M  style    R  restart    Q  quit"
                );
                return Ok(());
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, arg)),
        }
    }
    if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        return Err(io::Error::other(
            "Open butterfly in an interactive terminal.",
        ));
    }
    play(&art::decode()?, mode, once)
}
