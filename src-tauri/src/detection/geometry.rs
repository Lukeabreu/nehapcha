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

/// The captcha dialog relative to the anchor's top-left corner, at scale 1.
pub const DIALOG: [i32; 4] = [-45, -4, 250, 270];
/// The answer field and the OK button relative to the anchor's top-left corner, at scale 1.
pub const INPUT_POINT: [i32; 2] = [55, 149];
pub const CONFIRM_POINT: [i32; 2] = [80, 244];

/// Where the dialog and its two controls are on the screen, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub rect: Rect,
    pub input: (i32, i32),
    pub confirm: (i32, i32),
}

impl Placement {
    /// `anchor` is the anchor's top-left corner on the screen.
    pub fn from_anchor(rect: Rect, anchor: (i32, i32), scale: f32) -> Self {
        let at = |point: [i32; 2]| {
            (
                anchor.0 + scaled(point[0], scale),
                anchor.1 + scaled(point[1], scale),
            )
        };
        Self {
            rect,
            input: at(INPUT_POINT),
            confirm: at(CONFIRM_POINT),
        }
    }

    /// For a whole, unclipped dialog: the scale comes from its width.
    pub fn from_dialog(rect: Rect) -> Self {
        let scale = rect.width as f32 / DIALOG[2] as f32;
        let anchor = (
            rect.x - scaled(DIALOG[0], scale),
            rect.y - scaled(DIALOG[1], scale),
        );
        Self::from_anchor(rect, anchor, scale)
    }
}

fn scaled(value: i32, scale: f32) -> i32 {
    (value as f32 * scale).round() as i32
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
