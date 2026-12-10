use std::collections::HashMap;

use image::{GrayImage, imageops};
use opencv::{
    core::{self, Mat, Scalar, Size, no_array},
    imgproc,
    prelude::*,
};

use crate::capture::Frame;

use super::{
    geometry::{
        BLUR_SIGMA, MATCH_THRESHOLD, MAX_SCALE, MIN_SCALE, MIN_WINDOW_STD, REFINEMENT_OFFSETS, Rect,
    },
    watcher::ScaleSweep,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub x: i32,
    pub y: i32,
    pub scale: f32,
    pub score: f32,
}

pub fn valid_score(score: f32) -> Option<f32> {
    if !score.is_finite() {
        return Some(0.0);
    }
    (-1.001..=1.001).contains(&score).then_some(score)
}

pub trait Matcher {
    fn best_match(
        &mut self,
        frame: &Frame,
        anchor: &GrayImage,
        region: Rect,
        prefer_scale: Option<f32>,
    ) -> Option<Match>;
}

#[derive(Default)]
pub struct TemplateMatcher {
    sweep: ScaleSweep,
    sweep_scales: Vec<f32>,
}

impl TemplateMatcher {
    pub fn sweep_scales(&self) -> &[f32] {
        &self.sweep_scales
    }

    fn prepare_frame(frame: &Frame, region: Rect) -> Option<Mat> {
        let width = i32::try_from(frame.width).ok()?;
        let height = i32::try_from(frame.height).ok()?;
        let length = usize::try_from(frame.width)
            .ok()?
            .checked_mul(usize::try_from(frame.height).ok()?)?;
        if width == 0 || height == 0 || frame.gray.len() != length {
            return None;
        }
        if region.x < 0
            || region.y < 0
            || region.width == 0
            || region.height == 0
            || i64::from(region.x) + i64::from(region.width) > i64::from(width)
            || i64::from(region.y) + i64::from(region.height) > i64::from(height)
        {
            return None;
        }

        let mut source =
            Mat::new_rows_cols_with_default(height, width, core::CV_8UC1, Scalar::default())
                .ok()?;
        source.data_bytes_mut().ok()?.copy_from_slice(&frame.gray);
        let roi = Mat::roi(
            &source,
            core::Rect::new(
                region.x,
                region.y,
                region.width as i32,
                region.height as i32,
            ),
        )
        .ok()?
        .try_clone()
        .ok()?;
        let mut float = Mat::default();
        roi.convert_to(&mut float, core::CV_32FC1, 1.0, 0.0).ok()?;
        let mut blurred = Mat::default();
        imgproc::gaussian_blur(
            &float,
            &mut blurred,
            Size::default(),
            BLUR_SIGMA,
            BLUR_SIGMA,
            core::BORDER_DEFAULT,
            core::AlgorithmHint::ALGO_HINT_DEFAULT,
        )
        .ok()?;
        Some(blurred)
    }

    fn prepare_template(anchor: &GrayImage, scale: f32) -> Option<Mat> {
        if anchor.is_empty() || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let width = (anchor.width() as f32 * scale).round() as u32;
        let height = (anchor.height() as f32 * scale).round() as u32;
        if width == 0 || height == 0 {
            return None;
        }
        let resized = imageops::resize(anchor, width, height, imageops::FilterType::CatmullRom);
        let mut source = Mat::new_rows_cols_with_default(
            height as i32,
            width as i32,
            core::CV_8UC1,
            Scalar::default(),
        )
        .ok()?;
        source
            .data_bytes_mut()
            .ok()?
            .copy_from_slice(resized.as_raw());
        let mut float = Mat::default();
        source
            .convert_to(&mut float, core::CV_32FC1, 1.0, 0.0)
            .ok()?;
        let mut blurred = Mat::default();
        imgproc::gaussian_blur(
            &float,
            &mut blurred,
            Size::default(),
            BLUR_SIGMA,
            BLUR_SIGMA,
            core::BORDER_DEFAULT,
            core::AlgorithmHint::ALGO_HINT_DEFAULT,
        )
        .ok()?;
        Some(blurred)
    }

    fn match_at(frame: &Mat, anchor: &GrayImage, region: Rect, scale: f32) -> Option<Match> {
        let template = Self::prepare_template(anchor, scale)?;
        if template.cols() > frame.cols() || template.rows() > frame.rows() {
            return None;
        }
        let search_width = frame.cols();
        let search_height = frame.rows();
        let mut padded = Mat::default();
        core::copy_make_border(
            frame,
            &mut padded,
            0,
            template.rows() - 1,
            0,
            template.cols() - 1,
            core::BORDER_CONSTANT,
            Scalar::default(),
        )
        .ok()?;
        let result_width = search_width;
        let result_height = search_height;
        let mut scores = Mat::default();
        imgproc::match_template(
            &padded,
            &template,
            &mut scores,
            imgproc::TM_CCOEFF_NORMED,
            &no_array(),
        )
        .ok()?;
        if scores.cols() != result_width || scores.rows() != result_height {
            return None;
        }
        let mut sums = Mat::default();
        let mut squares = Mat::default();
        imgproc::integral2(&padded, &mut sums, &mut squares, core::CV_64F, core::CV_64F).ok()?;
        let (sums, squares) = (
            sums.data_typed::<f64>().ok()?,
            squares.data_typed::<f64>().ok()?,
        );
        let stride = usize::try_from(padded.cols()).ok()? + 1;
        let (template_width, template_height) = (
            usize::try_from(template.cols()).ok()?,
            usize::try_from(template.rows()).ok()?,
        );
        let area = (template_width * template_height) as f64;
        let window_variance = |x: usize, y: usize| {
            let top = y * stride;
            let bottom = (y + template_height) * stride;
            let total = |table: &[f64]| {
                table[bottom + x + template_width]
                    - table[top + x + template_width]
                    - table[bottom + x]
                    + table[top + x]
            };
            let mean = total(sums) / area;
            total(squares) / area - mean * mean
        };

        let mut best: Option<Match> = None;
        for y in 0..scores.rows() {
            for x in 0..scores.cols() {
                let visible_width = (frame.cols() - x).min(template.cols());
                let visible_height = (frame.rows() - y).min(template.rows());
                if visible_width * 10 < template.cols() * 9
                    || visible_height * 10 < template.rows() * 9
                {
                    continue;
                }
                // A flat window has no correlation to measure; OpenCV builds with IPP still score
                // some of them near 1.0 from rounding noise.
                if window_variance(x as usize, y as usize) < MIN_WINDOW_STD * MIN_WINDOW_STD {
                    continue;
                }
                let raw = *scores.at_2d::<f32>(y, x).ok()?;
                let Some(score) = valid_score(raw) else {
                    continue;
                };
                if best.is_none_or(|current| score > current.score) {
                    best = Some(Match { x, y, scale, score });
                }
            }
        }
        best.map(|found| Match {
            x: region.x + found.x,
            y: region.y + found.y,
            ..found
        })
    }
}

impl Matcher for TemplateMatcher {
    fn best_match(
        &mut self,
        frame: &Frame,
        anchor: &GrayImage,
        region: Rect,
        prefer_scale: Option<f32>,
    ) -> Option<Match> {
        self.sweep_scales.clear();
        let frame = Self::prepare_frame(frame, region)?;
        let mut cache = HashMap::<i32, Option<Match>>::new();
        let mut evaluate = |scale: f32| {
            let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
            let key = (scale * 1000.0).round() as i32;
            *cache
                .entry(key)
                .or_insert_with(|| Self::match_at(&frame, anchor, region, scale))
        };

        let mut starts = Vec::new();
        if let Some(scale) = prefer_scale.filter(|scale| scale.is_finite()) {
            let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
            self.sweep_scales.push(scale);
            if let Some(preferred) = evaluate(scale) {
                if preferred.score >= MATCH_THRESHOLD {
                    return Some(preferred);
                }
                starts.push(preferred);
            }
        }

        let batch = self.sweep.next_batch();
        self.sweep_scales.extend(batch.iter().copied());
        starts.extend(batch.into_iter().filter_map(&mut evaluate));
        for scale in [MIN_SCALE, MAX_SCALE] {
            if let Some(boundary) = evaluate(scale)
                && starts
                    .iter()
                    .all(|start: &Match| start.scale != boundary.scale)
            {
                starts.push(boundary);
            }
        }

        let mut best: Option<Match> = None;
        for start in starts {
            let mut candidate = start;
            for _ in 0..12 {
                let center = candidate.scale;
                let mut next = candidate;
                for offset in REFINEMENT_OFFSETS {
                    let scale = ((center + offset) * 1000.0).round() / 1000.0;
                    if !(MIN_SCALE..=MAX_SCALE).contains(&scale) {
                        continue;
                    }
                    if let Some(refined) = evaluate(scale)
                        && refined.score > next.score
                    {
                        next = refined;
                    }
                }
                if next.scale == candidate.scale {
                    break;
                }
                candidate = next;
            }
            if best.is_none_or(|current| candidate.score > current.score) {
                best = Some(candidate);
            }
        }
        let mut best = best?;
        best.score = valid_score(best.score)?;
        (best.score >= MATCH_THRESHOLD).then_some(best)
    }
}
