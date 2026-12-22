//! Face analysis: turns a camera frame into a `FaceReading`.

use crate::camera::Frame;

/// What one frame tells us about the user's face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceReading {
    /// Mean eye aspect ratio of both eyes (≈0.3 open, ≈0.05 closed).
    pub ear: f32,
    /// Head pitch in degrees; head-down is negative.
    pub pitch_deg: f32,
    /// Nose tip, image coords divided by image width.
    pub nose: (f32, f32),
    /// Distance between outer eye corners, divided by image width.
    pub eye_dist: f32,
}

pub trait Analyser {
    fn analyse(&mut self, f: &Frame) -> Option<FaceReading>;
}

const LEFT_EYE: [usize; 6] = [33, 160, 158, 133, 153, 144];
const RIGHT_EYE: [usize; 6] = [362, 385, 387, 263, 373, 380];

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Eye aspect ratio from six eye points: p1 outer corner, p2/p3 upper lid,
/// p4 inner corner, p5/p6 lower lid.
pub fn eye_aspect_ratio(p: [[f32; 2]; 6]) -> f32 {
    let w = dist2(p[0], p[3]);
    if w <= f32::EPSILON {
        return 0.0;
    }
    (dist2(p[1], p[5]) + dist2(p[2], p[4])) / (2.0 * w)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Head pitch in degrees from 3D landmarks (x right, y down, z away from
/// camera). Head-down is negative.
pub fn pitch_from_landmarks(lm: &[[f32; 3]]) -> f32 {
    let up = sub(lm[10], lm[152]);
    let across = sub(lm[263], lm[33]);
    let n = cross(across, up);
    (-n[1]).atan2(-n[2]).to_degrees()
}

/// Eye aspect ratio from the iris model's 16-point eyelid contour.
pub fn ear_from_eye_contour(c: &[[f32; 3]]) -> f32 {
    eye_aspect_ratio([0, 11, 13, 8, 5, 3].map(|i| [c[i][0], c[i][1]]))
}

/// Square crop of side `size` centred on (cx, cy), black outside the image,
/// scaled to `out` × `out`.
pub fn crop_square(img: &image::RgbImage, cx: f32, cy: f32, size: f32, out: u32) -> image::RgbImage {
    let side = size.max(1.0).ceil() as u32;
    let (x0, y0) = ((cx - size / 2.0).round() as i64, (cy - size / 2.0).round() as i64);
    let mut canvas = image::RgbImage::new(side, side);
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (sx0, sy0) = (x0.max(0), y0.max(0));
    let (sx1, sy1) = ((x0 + side as i64).min(w), (y0 + side as i64).min(h));
    if sx1 > sx0 && sy1 > sy0 {
        let part = image::imageops::crop_imm(img, sx0 as u32, sy0 as u32, (sx1 - sx0) as u32, (sy1 - sy0) as u32).to_image();
        image::imageops::replace(&mut canvas, &part, sx0 - x0, sy0 - y0);
    }
    image::imageops::resize(&canvas, out, out, image::imageops::FilterType::Triangle)
}

fn to_nhwc(img: &image::RgbImage) -> ndarray::Array4<f32> {
    let (w, h) = img.dimensions();
    let mut a = ndarray::Array4::<f32>::zeros((1, h as usize, w as usize, 3));
    for (x, y, p) in img.enumerate_pixels() {
        for ch in 0..3 {
            a[[0, y as usize, x as usize, ch]] = p[ch] as f32 / 255.0;
        }
    }
    a
}

/// Build a reading from 468 landmarks in image pixel units.
pub fn reading_from_landmarks(lm: &[[f32; 3]], img_w: f32) -> FaceReading {
    let eye = |idx: [usize; 6]| eye_aspect_ratio(idx.map(|i| [lm[i][0], lm[i][1]]));
    let ear = (eye(LEFT_EYE) + eye(RIGHT_EYE)) / 2.0;
    let eye_dist = dist2([lm[33][0], lm[33][1]], [lm[263][0], lm[263][1]]) / img_w;
    FaceReading {
        ear,
        pitch_deg: pitch_from_landmarks(lm),
        nose: (lm[1][0] / img_w, lm[1][1] / img_w),
        eye_dist,
    }
}

/// Face detector (YuNet) + landmark model (MediaPipe Face Mesh), both
/// embedded in the binary.
pub struct OnnxAnalyser {
    detector: ort::session::Session,
    landmarks: ort::session::Session,
    iris: ort::session::Session,
    _env: ort::environment::Environment,
}

static YUNET: &[u8] = include_bytes!("../models/face_detection_yunet_2023mar.onnx");
static FACE_MESH: &[u8] = include_bytes!("../models/face_landmark.onnx");
static IRIS: &[u8] = include_bytes!("../models/iris_landmark.onnx");
const IRIS_SIZE: u32 = 64;
/// Eye crop side as a multiple of the corner-to-corner eye width.
const IRIS_CROP: f32 = 2.3;
const DET_SIZE: u32 = 640;
const LM_SIZE: u32 = 192;
const DET_MIN_SCORE: f32 = 0.6;

impl OnnxAnalyser {
    pub fn new() -> anyhow::Result<Self> {
        let e = |e: ort::Error| anyhow::anyhow!("onnx: {e}");
        let env = ort::init().with_name("wake-up-buddy").build().map_err(e)?;
        let mk = |b: &[u8]| -> anyhow::Result<ort::session::Session> {
            ort::session::Session::builder(&env)
                .map_err(e)?
                .with_intra_threads(2)
                .map_err(|x| anyhow::anyhow!("onnx: {x}"))?
                .commit_from_memory(b)
                .map_err(|x| anyhow::anyhow!("onnx: {x}"))
        };
        Ok(Self { detector: mk(YUNET)?, landmarks: mk(FACE_MESH)?, iris: mk(IRIS)?, _env: env })
    }

    /// Best face box (x, y, w, h) in original image pixels.
    pub(crate) fn detect(&mut self, img: &image::RgbImage) -> anyhow::Result<Option<[f32; 4]>> {
        let (w, h) = img.dimensions();
        let scale = DET_SIZE as f32 / w.max(h) as f32;
        let (rw, rh) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        let resized = image::imageops::resize(img, rw, rh, image::imageops::FilterType::Triangle);
        let s = DET_SIZE as usize;
        let mut input = ndarray::Array4::<f32>::zeros((1, 3, s, s));
        for (x, y, p) in resized.enumerate_pixels() {
            // YuNet wants BGR, 0-255
            input[[0, 0, y as usize, x as usize]] = p[2] as f32;
            input[[0, 1, y as usize, x as usize]] = p[1] as f32;
            input[[0, 2, y as usize, x as usize]] = p[0] as f32;
        }
        let out = self.detector.run(ort::inputs!["input" => ort::value::TensorRef::from_array_view(&input)?])?;
        let mut best: Option<(f32, [f32; 4])> = None;
        for stride in [8usize, 16, 32] {
            let cls = out[format!("cls_{stride}").as_str()].try_extract_array::<f32>()?;
            let obj = out[format!("obj_{stride}").as_str()].try_extract_array::<f32>()?;
            let bbox = out[format!("bbox_{stride}").as_str()].try_extract_array::<f32>()?;
            let cols = s / stride;
            for i in 0..cols * cols {
                let score = (cls[[0, i, 0]].clamp(0.0, 1.0) * obj[[0, i, 0]].clamp(0.0, 1.0)).sqrt();
                if score < DET_MIN_SCORE || best.is_some_and(|(b, _)| b >= score) {
                    continue;
                }
                let (r, c) = ((i / cols) as f32, (i % cols) as f32);
                let st = stride as f32;
                let cx = (c + bbox[[0, i, 0]]) * st;
                let cy = (r + bbox[[0, i, 1]]) * st;
                let bw = bbox[[0, i, 2]].exp() * st;
                let bh = bbox[[0, i, 3]].exp() * st;
                best = Some((score, [(cx - bw / 2.0) / scale, (cy - bh / 2.0) / scale, bw / scale, bh / scale]));
            }
        }
        Ok(best.map(|(_, b)| b))
    }

    /// 468 landmarks in original image pixels, or None if the model says no face.
    pub(crate) fn landmarks(&mut self, img: &image::RgbImage, b: [f32; 4]) -> anyhow::Result<Option<Vec<[f32; 3]>>> {
        let size = b[2].max(b[3]) * 1.5;
        let (cx, cy) = (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
        let (x0, y0) = (cx - size / 2.0, cy - size / 2.0);
        let k = size / LM_SIZE as f32;
        let input = to_nhwc(&crop_square(img, cx, cy, size, LM_SIZE));
        let out = self.landmarks.run(ort::inputs!["input_1" => ort::value::TensorRef::from_array_view(&input)?])?;
        let presence = out["conv2d_31"].try_extract_array::<f32>()?;
        let logit = *presence.iter().next().unwrap_or(&-10.0);
        if 1.0 / (1.0 + (-logit).exp()) < 0.5 {
            return Ok(None);
        }
        let raw = out["conv2d_21"].try_extract_array::<f32>()?;
        let v: Vec<f32> = raw.iter().copied().collect();
        Ok(Some(v.chunks(3).map(|c| [x0 + c[0] * k, y0 + c[1] * k, c[2] * k]).collect()))
    }
}

impl OnnxAnalyser {
    /// EAR of one eye from the iris model, given its two corner landmarks.
    /// `mirror` flips the crop so a right eye looks like a left eye.
    pub(crate) fn eye_ear(&mut self, img: &image::RgbImage, a: [f32; 3], b: [f32; 3], mirror: bool) -> anyhow::Result<f32> {
        Ok(ear_from_eye_contour(&self.eye_contour(img, a, b, mirror)?))
    }

    /// The iris model's 71 eye points (64-px crop space).
    pub(crate) fn eye_contour(&mut self, img: &image::RgbImage, a: [f32; 3], b: [f32; 3], mirror: bool) -> anyhow::Result<Vec<[f32; 3]>> {
        let width = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        let mut crop = crop_square(img, (a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, width * IRIS_CROP, IRIS_SIZE);
        if mirror {
            crop = image::imageops::flip_horizontal(&crop);
        }
        let input = to_nhwc(&crop);
        let out = self.iris.run(ort::inputs!["input_1" => ort::value::TensorRef::from_array_view(&input)?])?;
        let raw = out["output_eyes_contours_and_brows"].try_extract_array::<f32>()?;
        let v: Vec<f32> = raw.iter().copied().collect();
        Ok(v.chunks(3).map(|c| [c[0], c[1], c[2]]).collect())
    }
}

impl Analyser for OnnxAnalyser {
    fn analyse(&mut self, f: &Frame) -> Option<FaceReading> {
        let b = self.detect(&f.rgb).ok()??;
        let lm = self.landmarks(&f.rgb, b).ok()??;
        if lm.len() < 468 {
            return None;
        }
        let mut r = reading_from_landmarks(&lm, f.rgb.width() as f32);
        let left = self.eye_ear(&f.rgb, lm[33], lm[133], false).ok()?;
        let right = self.eye_ear(&f.rgb, lm[263], lm[362], true).ok()?;
        r.ear = (left + right) / 2.0;
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eye(h: f32) -> [[f32; 2]; 6] {
        // p1 outer corner, p2/p3 upper lid, p4 inner corner, p5/p6 lower lid
        [[0.0, 0.0], [0.33, -h], [0.66, -h], [1.0, 0.0], [0.66, h], [0.33, h]]
    }

    #[test]
    fn ear_open_eye_fixture() {
        assert!((eye_aspect_ratio(eye(0.15)) - 0.30).abs() < 0.01);
    }

    #[test]
    fn ear_closed_eye_fixture() {
        assert!((eye_aspect_ratio(eye(0.025)) - 0.05).abs() < 0.01);
    }

    /// A synthetic frontal face: only the landmarks pitch uses are meaningful.
    fn frontal() -> Vec<[f32; 3]> {
        let mut lm = vec![[0.0f32; 3]; 468];
        lm[10] = [0.0, -100.0, 0.0]; // forehead
        lm[152] = [0.0, 100.0, 0.0]; // chin
        lm[33] = [-60.0, -20.0, 0.0]; // outer eye corner (image left)
        lm[263] = [60.0, -20.0, 0.0]; // outer eye corner (image right)
        lm
    }

    /// Tilt the head forward (chin toward chest) by `deg` degrees.
    fn tilt_down(lm: &[[f32; 3]], deg: f32) -> Vec<[f32; 3]> {
        let t = deg.to_radians();
        lm.iter()
            .map(|p| [p[0], p[1] * t.cos() - p[2] * t.sin(), p[1] * t.sin() + p[2] * t.cos()])
            .collect()
    }

    #[test]
    fn pitch_of_frontal_face_is_zero() {
        assert!(pitch_from_landmarks(&frontal()).abs() < 1.0);
    }

    #[test]
    fn pitch_of_face_rotated_down_30() {
        let p = pitch_from_landmarks(&tilt_down(&frontal(), 30.0));
        assert!((p + 30.0).abs() < 1.0, "pitch was {p}");
    }

    #[test]
    fn analyse_blank_frame_is_none() {
        let mut a = OnnxAnalyser::new().unwrap();
        let f = Frame { rgb: image::RgbImage::new(640, 480) };
        assert_eq!(a.analyse(&f), None);
    }

    #[test]
    fn ear_from_iris_contour_fixture() {
        let mut c = vec![[0.0f32; 3]; 71];
        c[0] = [0.0, 0.0, 0.0];
        c[8] = [1.0, 0.0, 0.0];
        c[11] = [0.33, -0.15, 0.0];
        c[13] = [0.66, -0.15, 0.0];
        c[5] = [0.66, 0.15, 0.0];
        c[3] = [0.33, 0.15, 0.0];
        assert!((ear_from_eye_contour(&c) - 0.30).abs() < 0.01);
    }

    #[test]
    fn crop_square_pads_outside_with_black_and_scales() {
        let mut img = image::RgbImage::from_pixel(100, 100, image::Rgb([200, 200, 200]));
        img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        // centred on the top-left corner: left/top half is outside the image
        let c = crop_square(&img, 0.0, 0.0, 40.0, 20);
        assert_eq!(c.dimensions(), (20, 20));
        assert_eq!(c.get_pixel(2, 2).0, [0, 0, 0]);
        assert!(c.get_pixel(17, 17).0[0] > 150);
    }
}
