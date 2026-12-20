use butterfly::art::{decode, Grid, Mode, EMPTY, FRAMES};
use butterfly::FPS;

#[test]
fn full_clip_renders_in_order() {
    let data = decode().unwrap();
    assert_eq!(FRAMES as u64 * 1000 / FPS, 10100);
    let grid = Grid::fit(80, 30, 2.0);
    let mut previous = Vec::new();
    let mut changes = 0;
    for frame in 0..FRAMES {
        let cells = grid.render(&data, frame, Mode::Dots);
        assert_eq!(cells.len(), grid.width * grid.height);
        assert!(cells
            .iter()
            .any(|cell| cell.fg[0].saturating_sub(cell.fg[1]) > 30));
        assert!(cells.iter().any(|cell| ('⠁'..='⣿').contains(&cell.ch)));
        changes += usize::from(cells != previous);
        previous = cells;
    }
    assert!(changes > 290);
}

#[test]
fn modes_fit_terminal_bounds() {
    let data = decode().unwrap();
    for (cols, rows) in [(1, 1), (20, 80), (120, 30), (96, 62), (260, 140)] {
        let grid = Grid::fit(cols, rows, 2.0);
        assert!(grid.left + grid.width <= cols as usize);
        assert!(grid.top + grid.height <= rows as usize);
        for mode in [Mode::Dots, Mode::Blocks, Mode::Ascii] {
            let cells = grid.render(&data, 60, mode);
            assert_eq!(cells.len(), grid.width * grid.height);
            if mode == Mode::Ascii {
                assert!(cells.iter().all(|cell| cell.ch.is_ascii()));
            }
            if mode == Mode::Blocks {
                assert!(cells.iter().all(|cell| *cell == EMPTY || cell.ch == '▀'));
            }
        }
    }
}

#[test]
fn playback_reverses_without_repeating_endpoints() {
    let expected = (0..FRAMES).chain((1..FRAMES - 1).rev()).cycle();
    for (index, frame) in expected.take(4 * FRAMES).enumerate() {
        assert_eq!(butterfly::art::playback_frame(index), frame);
    }
}
