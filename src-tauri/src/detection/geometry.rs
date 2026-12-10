pub(crate) const MIN_SCALE: f32 = 0.5;
pub(crate) const MAX_SCALE: f32 = 2.5;
pub(crate) const SCALE_STEP: f32 = 0.1;
pub(crate) const MATCH_THRESHOLD: f32 = 0.85;
pub(crate) const BLUR_SIGMA: f64 = 1.2;
/// Gray levels of contrast a window needs before its match score means anything.
pub(crate) const MIN_WINDOW_STD: f64 = 1.0;
pub(crate) const REFINEMENT_OFFSETS: [f32; 4] = [-0.1, -0.05, 0.05, 0.1];
pub(crate) const SWEEP_LANES: usize = 3;
pub(crate) const SWEEP_LANE_SIZE: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Full,
    Center,
}

pub fn search_region(width: u32, height: u32, mode: SearchMode) -> Rect {
    match mode {
        SearchMode::Full => Rect::new(0, 0, width, height),
        SearchMode::Center => Rect::new(
            (width / 5) as i32,
            (height / 5) as i32,
            width.saturating_mul(3) / 5,
            height.saturating_mul(3) / 5,
        ),
    }
}

pub(crate) fn scale_at(index: usize) -> f32 {
    ((MIN_SCALE + index as f32 * SCALE_STEP) * 10.0).round() / 10.0
}
