use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

use image::{GrayImage, ImageReader, imageops};

use crate::{
    captcha::session::CaptchaEventKind,
    capture::{CaptureError, CaptureSource, Frame},
};

use super::{
    geometry::{Rect, SearchMode, search_region},
    matcher::{Matcher, TemplateMatcher, valid_score},
    watcher::{Presence, PresenceEvent, ScaleSweep, Watcher},
};

fn anchor() -> GrayImage {
    ImageReader::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/daeva-anchor.png"))
        .unwrap()
        .decode()
        .unwrap()
        .to_luma8()
}

fn frame_with_anchor_at(scale: f32, x: i64, y: i64) -> (Frame, GrayImage, i32, i32) {
    let anchor = anchor();
    let width = (f64::from(anchor.width()) * f64::from(scale)).round() as u32;
    let height = (f64::from(anchor.height()) * f64::from(scale)).round() as u32;
    let resized = imageops::resize(&anchor, width, height, imageops::FilterType::CatmullRom);
    let mut frame = GrayImage::from_pixel(500, 500, image::Luma([0]));
    imageops::replace(&mut frame, &resized, x, y);
    (
        Frame {
            width: 500,
            height: 500,
            gray: frame.into_raw(),
            captured_at_ms: 1_000,
            origin_x: 0,
            origin_y: 0,
        },
        anchor,
        x as i32,
        y as i32,
    )
}

fn frame_with_anchor(scale: f32) -> (Frame, GrayImage, i32, i32) {
    frame_with_anchor_at(scale, 120, 140)
}

#[test]
fn matcher_finds_the_aion_anchor_at_reference_scale() {
    let (frame, anchor, x, y) = frame_with_anchor(1.0);
    let found = TemplateMatcher::default()
        .best_match(
            &frame,
            &anchor,
            search_region(500, 500, SearchMode::Full),
            None,
        )
        .unwrap();

    assert!((found.x - x).abs() <= 2);
    assert!((found.y - y).abs() <= 2);
    assert!((found.scale - 1.0).abs() <= 0.05);
    assert!(found.score >= 0.85);
}

#[test]
fn matcher_finds_the_aion_anchor_at_extreme_scales() {
    for scale in [0.5, 2.5] {
        let (frame, anchor, x, y) = frame_with_anchor(scale);
        let found = TemplateMatcher::default()
            .best_match(
                &frame,
                &anchor,
                search_region(500, 500, SearchMode::Full),
                None,
            )
            .unwrap();

        assert!((found.x - x).abs() <= 2, "x at scale {scale}");
        assert!((found.y - y).abs() <= 2, "y at scale {scale}");
        assert!((found.scale - scale).abs() <= 0.05, "scale {scale}");
    }
}

#[test]
fn matcher_uses_three_scales_per_tick_and_preferred_scale_first() {
    let (frame, anchor, _, _) = frame_with_anchor(1.0);
    let mut matcher = TemplateMatcher::default();

    matcher
        .best_match(
            &frame,
            &anchor,
            search_region(500, 500, SearchMode::Full),
            Some(1.0),
        )
        .unwrap();
    assert_eq!(matcher.sweep_scales(), &[1.0]);

    matcher
        .best_match(
            &frame,
            &anchor,
            search_region(500, 500, SearchMode::Full),
            None,
        )
        .unwrap();
    assert_eq!(matcher.sweep_scales(), &[0.5, 1.2, 1.9]);
}

#[test]
fn matcher_rejects_templates_with_less_than_ninety_percent_visible() {
    let (frame, anchor, _, _) = frame_with_anchor_at(2.5, 490, 140);

    assert!(
        TemplateMatcher::default()
            .best_match(
                &frame,
                &anchor,
                search_region(500, 500, SearchMode::Full),
                None
            )
            .is_none()
    );
}

#[test]
fn invalid_scores_are_never_selected() {
    assert_eq!(valid_score(f32::NAN), Some(0.0));
    assert_eq!(valid_score(f32::INFINITY), Some(0.0));
    assert_eq!(valid_score(1.001), Some(1.001));
    assert_eq!(valid_score(1.002), None);
    assert_eq!(valid_score(-1.002), None);
}

#[test]
fn matcher_rejects_flat_and_unrelated_frames() {
    let anchor = anchor();
    let flat = Frame {
        width: 400,
        height: 400,
        gray: vec![128; 160_000],
        captured_at_ms: 0,
        origin_x: 0,
        origin_y: 0,
    };
    let unrelated = Frame {
        width: 400,
        height: 400,
        gray: (0..160_000).map(|index| (index % 251) as u8).collect(),
        captured_at_ms: 0,
        origin_x: 0,
        origin_y: 0,
    };

    let mut matcher = TemplateMatcher::default();
    assert!(
        matcher
            .best_match(&flat, &anchor, Rect::new(0, 0, 400, 400), None)
            .is_none()
    );
    assert!(
        matcher
            .best_match(&unrelated, &anchor, Rect::new(0, 0, 400, 400), None)
            .is_none()
    );
}

#[test]
fn center_search_uses_the_middle_sixty_percent() {
    assert_eq!(
        search_region(1000, 800, SearchMode::Center),
        Rect::new(200, 160, 600, 480)
    );
    assert_eq!(
        search_region(1000, 800, SearchMode::Full),
        Rect::new(0, 0, 1000, 800)
    );
}

#[test]
fn presence_requires_two_hits_and_three_misses() {
    let mut presence = Presence::default();
    assert_eq!(presence.update(false), None);
    assert_eq!(presence.update(true), None);
    assert_eq!(presence.update(true), Some(PresenceEvent::Appeared));
    assert_eq!(presence.update(false), None);
    assert_eq!(presence.update(true), None);
    assert_eq!(presence.update(false), None);
    assert_eq!(presence.update(false), None);
    assert_eq!(presence.update(false), Some(PresenceEvent::Gone));
}

#[test]
fn scale_sweep_interleaves_three_scales_per_tick() {
    let mut sweep = ScaleSweep::default();
    assert_eq!(sweep.next_batch(), vec![0.5, 1.2, 1.9]);
    assert_eq!(sweep.next_batch(), vec![0.6, 1.3, 2.0]);
}

struct FakeCapture {
    frames: VecDeque<Result<Frame, CaptureError>>,
    resets: Arc<Mutex<usize>>,
}

impl CaptureSource for FakeCapture {
    fn grab(&mut self) -> Result<Frame, CaptureError> {
        self.frames.pop_front().unwrap()
    }

    fn reset(&mut self) -> Result<(), CaptureError> {
        *self.resets.lock().unwrap() += 1;
        Ok(())
    }
}

struct FakeMatcher {
    results: VecDeque<Option<super::matcher::Match>>,
}

impl Matcher for FakeMatcher {
    fn best_match(
        &mut self,
        _frame: &Frame,
        _anchor: &GrayImage,
        _region: Rect,
        _prefer_scale: Option<f32>,
    ) -> Option<super::matcher::Match> {
        self.results.pop_front().unwrap_or(None)
    }
}

fn fake_frame(timestamp: u64) -> Frame {
    Frame {
        width: 10,
        height: 10,
        gray: vec![0; 100],
        captured_at_ms: timestamp,
        origin_x: 0,
        origin_y: 0,
    }
}

fn fake_match() -> super::matcher::Match {
    super::matcher::Match {
        x: 0,
        y: 0,
        scale: 1.0,
        score: 0.99,
    }
}

#[test]
fn watcher_debounces_matches_into_captcha_events() {
    let capture = FakeCapture {
        frames: (0..5).map(|index| Ok(fake_frame(index * 500))).collect(),
        resets: Arc::default(),
    };
    let matcher = FakeMatcher {
        results: vec![Some(fake_match()), Some(fake_match()), None, None, None].into(),
    };
    let mut watcher = Watcher::new(Box::new(capture), Box::new(matcher), anchor(), "pc-test");

    assert!(watcher.tick(0).unwrap().is_empty());
    let appeared = watcher.tick(500).unwrap();
    assert_eq!(appeared.len(), 1);
    assert_eq!(appeared[0].kind, CaptchaEventKind::Appeared);
    assert!(watcher.tick(1_000).unwrap().is_empty());
    assert!(watcher.tick(1_500).unwrap().is_empty());
    let gone = watcher.tick(2_000).unwrap();
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].kind, CaptchaEventKind::Gone);
}

#[test]
fn capture_errors_do_not_advance_sessions_and_stall_resets_source() {
    let resets = Arc::new(Mutex::new(0));
    let capture = FakeCapture {
        frames: vec![
            Err(CaptureError::Unavailable("test")),
            Ok(fake_frame(500)),
            Ok(fake_frame(1_000)),
        ]
        .into(),
        resets: resets.clone(),
    };
    let matcher = FakeMatcher {
        results: vec![Some(fake_match()), Some(fake_match())].into(),
    };
    let mut watcher = Watcher::new(Box::new(capture), Box::new(matcher), anchor(), "pc-test");

    assert!(watcher.tick(0).is_err());
    assert!(watcher.tick(500).unwrap().is_empty());
    let appeared = watcher.tick(1_000).unwrap();
    assert_eq!(appeared.len(), 1);
    assert_eq!(appeared[0].session_id, 1);

    let mut stalled = Watcher::new(
        Box::new(FakeCapture {
            frames: vec![
                Err(CaptureError::Unavailable("first")),
                Err(CaptureError::Unavailable("second")),
                Err(CaptureError::Unavailable("third")),
            ]
            .into(),
            resets: resets.clone(),
        }),
        Box::new(FakeMatcher {
            results: VecDeque::new(),
        }),
        anchor(),
        "pc-test",
    );
    assert!(stalled.tick(0).is_err());
    assert!(stalled.tick(1_000).is_err());
    assert!(stalled.tick(3_500).is_err());
    assert_eq!(*resets.lock().unwrap(), 1);
}
