use std::io;

const WIDTH: usize = 184;
const HEIGHT: usize = 248;
pub const FRAMES: usize = 303;
pub const PERIOD: usize = 2 * (FRAMES - 1);

pub fn playback_frame(index: usize) -> usize {
    let phase = index % PERIOD;
    phase.min(PERIOD - phase)
}
const AREA: usize = WIDTH * HEIGHT;

pub fn decode() -> io::Result<Vec<u8>> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
        include_bytes!("../wings.bin"),
        FRAMES * AREA,
    )
    .ok()
    .filter(|data| data.len() == FRAMES * AREA)
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Damaged animation"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Dots,
    Blocks,
    Ascii,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Self::Dots => Self::Blocks,
            Self::Blocks => Self::Ascii,
            Self::Ascii => Self::Dots,
        }
    }
}

pub type Color = [u8; 3];
pub const NIGHT: Color = [9, 10, 15];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
}

pub const EMPTY: Cell = Cell {
    ch: ' ',
    fg: NIGHT,
    bg: NIGHT,
};

#[derive(Default, Clone, Copy)]
struct Sample {
    light: f32,
    rose: f32,
}

impl Sample {
    fn mean(dots: &[Self]) -> Self {
        let mut value = Self::default();
        for dot in dots {
            value.light += dot.light;
            value.rose += dot.rose;
        }
        value.light /= dots.len() as f32;
        value.rose /= dots.len() as f32;
        value
    }

    fn color(self, light: f32) -> Color {
        if light < 0.012 {
            return NIGHT;
        }
        let pink = ((self.rose / self.light.max(0.001) - 0.2) * 1.7).clamp(0., 1.);
        let t = light.clamp(0., 1.);
        let core = (self.light - 0.4).max(0.) / 0.6;
        let green = 244. - pink * (177. - 141. * core);
        let blue = 232. + pink * (107. * core - 95.);
        [
            (9. + 246. * t) as u8,
            (10. + green * t) as u8,
            (15. + blue * t) as u8,
        ]
    }
}

fn dots_cell(dots: &[Sample; 8], mean: Sample, x: usize, y: usize) -> Cell {
    const BITS: [u8; 8] = [1, 8, 2, 16, 4, 32, 64, 128];
    const SCREEN: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut mask = 0u8;
    let mut peak = 0.0f32;
    let mut best = 0;
    for (i, dot) in dots.iter().enumerate() {
        let threshold = SCREEN[i / 2][(x * 2 + i % 2 + 2 * (y % 2)) % 4] as f32;
        let cutoff = (threshold + 0.5) / 16.;
        if dot.light > 0.58 * cutoff + 0.42 * mean.light {
            mask |= BITS[i];
        }
        if dot.light > peak {
            peak = dot.light;
            best = BITS[i];
        }
    }
    let tone = mean.light;
    if mask == 0 {
        if peak < 0.09 {
            return EMPTY;
        }
        mask = best;
    }
    let upper = Sample::mean(&dots[..4]);
    let lower = Sample::mean(&dots[4..]);
    if (upper.light - lower.light).abs() > 0.44 {
        return halves(upper, lower);
    }
    let light = mean.color(peak * 2.0 + tone * 1.7);
    let shadow = mean.color((tone - 0.14).max(0.) * 0.99);
    let (fg, bg, bits) = if tone >= 0.52 {
        (NIGHT, mean.color(tone * 1.08), !mask)
    } else {
        (light, shadow, mask)
    };
    let ch = if bits == 0 {
        ' '
    } else {
        char::from_u32(0x2800 + bits as u32).unwrap()
    };
    Cell { ch, fg, bg }
}

fn halves(top: Sample, bottom: Sample) -> Cell {
    let fg = top.color(top.light * 1.09);
    let bg = bottom.color(bottom.light * 1.09);
    Cell { ch: '▀', fg, bg }
}

fn cell(dots: [Sample; 8], mode: Mode, x: usize, y: usize) -> Cell {
    let mean = Sample::mean(&dots);
    if mean.light < 0.006 {
        return EMPTY;
    }
    match mode {
        Mode::Dots => dots_cell(&dots, mean, x, y),
        Mode::Blocks => halves(Sample::mean(&dots[..4]), Sample::mean(&dots[4..])),
        Mode::Ascii => {
            const RAMP: &[u8] = b" .:;+=*ox%#@";
            let index = (mean.light * RAMP.len() as f32 + 0.65) as usize;
            let ch = RAMP[index.min(RAMP.len() - 1)] as char;
            Cell {
                ch,
                fg: mean.color(0.32 + mean.light * 1.55),
                bg: NIGHT,
            }
        }
    }
}

pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub left: usize,
    pub top: usize,
}

impl Grid {
    pub fn fit(cols: u16, rows: u16, aspect: f32) -> Self {
        let ratio = WIDTH as f32 * aspect / HEIGHT as f32;
        let height = (rows as f32)
            .min(cols as f32 / ratio)
            .min(HEIGHT as f32 / 2.);
        let width = ((height * ratio).round() as usize).max(1);
        let height = (height.round() as usize).max(1);
        Self {
            width,
            height,
            left: (cols as usize).saturating_sub(width) / 2,
            top: (rows as usize).saturating_sub(height) / 2,
        }
    }

    fn sample(&self, frame: &[u8], x: usize, y: usize) -> Sample {
        let w = self.width * 2;
        let h = self.height * 4;
        let x0 = x * WIDTH;
        let y0 = y * HEIGHT;
        let x1 = x0 + WIDTH;
        let y1 = y0 + HEIGHT;
        let mut light = 0;
        let mut rose = 0;
        for sy in y0 / h..y1.div_ceil(h) {
            let dy = y1.min((sy + 1) * h) - y0.max(sy * h);
            for sx in x0 / w..x1.div_ceil(w) {
                let dx = x1.min((sx + 1) * w) - x0.max(sx * w);
                let value = frame[sy * WIDTH + sx];
                let weight = (value & 31) as usize * dx * dy;
                light += weight;
                if value & 32 != 0 {
                    rose += weight;
                }
            }
        }
        let scale = 1. / (AREA * 31) as f32;
        Sample {
            light: light as f32 * scale,
            rose: rose as f32 * scale,
        }
    }

    pub fn render(&self, data: &[u8], frame: usize, mode: Mode) -> Vec<Cell> {
        let frame = &data[frame * AREA..(frame + 1) * AREA];
        let mut cells = Vec::with_capacity(self.width * self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                let dots =
                    std::array::from_fn(|i| self.sample(frame, x * 2 + i % 2, y * 4 + i / 2));
                cells.push(cell(dots, mode, x, y));
            }
        }
        cells
    }
}
