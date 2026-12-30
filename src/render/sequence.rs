use crate::{
    App, LIMIT,
    storage::{json_bytes, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use image::Pixel;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

pub(crate) fn movie_limits(format: &str) -> (u64, u64) {
    if matches!(format, "mp4" | "frames") {
        (1920, 1440)
    } else {
        (960, 320)
    }
}

pub(crate) fn movie_rate(report: &mut Value, format: &str, count: u64, pixels: u64, fps: u64) {
    if matches!(format, "mp4" | "both") && (count > 480 || pixels > 320_000_000) {
        report["mp4_maxrate_kbps"] = json!(LIMIT as u64 * 8 * 9 * fps / (10_000 * count));
    }
}

fn encode_movie(folder: &Path, kind: &str, fps: u64, maxrate: Option<u64>) -> Result<Vec<u8>> {
    let filename = format!("animation.{kind}");
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.current_dir(folder).args([
        "-nostdin",
        "-loglevel",
        "error",
        "-framerate",
        &fps.to_string(),
        "-i",
        "frame_%04d.png",
    ]);
    if kind == "gif" {
        ffmpeg.args([
            "-filter_complex",
            "[0:v]split[x][y];[x]palettegen=reserve_transparent=0[p];[y][p]paletteuse=dither=none",
            "-loop",
            "0",
        ]);
    } else {
        ffmpeg.args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "fast",
            "-crf",
            "14",
            "-movflags",
            "+faststart",
        ]);
        if let Some(rate) = maxrate {
            let buffer = (rate * 2).min(LIMIT as u64 * 8 / 20_000);
            ffmpeg.args([
                "-maxrate",
                &format!("{rate}k"),
                "-bufsize",
                &format!("{buffer}k"),
            ]);
        }
    }
    let output = ffmpeg
        .arg(&filename)
        .output()
        .context("Install FFmpeg for animation rendering")?;
    ensure!(
        output.status.success(),
        "FFmpeg: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let path = folder.join(filename);
    if kind == "mp4" && maxrate.is_some() {
        ensure!(
            fs::metadata(&path)?.len() <= LIMIT as u64,
            "MP4 exceeds 32 MiB"
        );
    }
    Ok(fs::read(path)?)
}

fn flatten(
    img: &mut image::RgbaImage,
    background: Option<texture::Pixel>,
    emission: Option<&image::RgbaImage>,
    ambient: f64,
    gain: f64,
) -> u32 {
    let (w, h) = img.dimensions();
    let mut margin = w.min(h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let light = emission.map(|m| m.get_pixel(x, y));
        if p[3] > 0 || (gain > 0. && light.is_some_and(|l| l[0] | l[1] | l[2] != 0)) {
            margin = margin.min(x.min(y).min(w - 1 - x).min(h - 1 - y));
        }
        if ambient != 1. {
            for c in &mut p.0[..3] {
                *c = (f64::from(*c) * ambient).round() as u8;
            }
        }
        if let Some(mut opaque) = background.filter(|_| p[3] < 255) {
            opaque.blend(p);
            *p = opaque;
        }
        if let Some(light) = light {
            for i in 0..3 {
                p[i] = p[i].saturating_add((f64::from(light[i]) * gain).round() as u8);
            }
        }
    }
    margin
}

pub fn frame(reply: &mut Value, args: &Value, movie: bool) -> Result<(image::RgbaImage, u32)> {
    let ambient = args["ambient"].as_f64().unwrap_or(1.);
    let gain = args["gain"].as_f64().unwrap_or(1.);
    ensure!(
        (0.0..=1.).contains(&ambient) && (0.0..=2.).contains(&gain),
        "Use ambient 0..1 and gain 0..2"
    );
    let mut img = texture::from_b64(text(reply, "data")?)?;
    let fields = reply.as_object_mut().context("Malformed preview")?;
    fields.remove("data");
    let light = fields
        .remove("light_data")
        .map(|v| texture::from_b64(v.as_str().context("Invalid light pass")?))
        .transpose()?;
    ensure!(
        light
            .as_ref()
            .is_none_or(|m| m.dimensions() == img.dimensions()),
        "Unexpected light pass size"
    );
    let background = if movie || light.is_some() || args.get("background").is_some() {
        let p = texture::color(args["background"].as_str().unwrap_or("100f18"))?;
        ensure!(p[3] == 255, "Use an opaque background");
        Some(p)
    } else {
        None
    };
    let margin = flatten(&mut img, background, light.as_ref(), ambient, gain);
    Ok((img, margin))
}

impl App {
    fn frames(&self, a: &Value, session: &Value, dir: &Path) -> Result<Value> {
        let fps = a["fps"].as_u64().unwrap_or(25);
        let size = a["size"].as_u64().unwrap_or(384);
        let length = session["length"]
            .as_f64()
            .context("Invalid animation length")?;
        let start = a["start"].as_f64().unwrap_or(0.);
        let duration = a["duration"].as_f64().unwrap_or(length - start);
        ensure!(
            start >= 0. && duration > 0. && start + duration <= length + 1e-6,
            "Interval outside animation"
        );
        let count = (duration * fps as f64).round() as u64;
        ensure!(
            (1..=50).contains(&fps) && (64..=1024).contains(&size) && size.is_multiple_of(2),
            "Use fps 1..50 and even size 64..1024"
        );
        ensure!(
            (1..=480).contains(&count) && count * size * size <= 110_000_000,
            "Use 1..480 frames and at most 110 million pixels"
        );
        ensure!(
            start + duration * (count - 1) as f64 / count as f64 <= 1000.,
            "Frame outside editor timeline (0..1000 seconds)"
        );
        let mut args = a.clone();
        args["size"] = json!(size);
        args["token"] = session["token"].clone();
        args["revision"] = session["revision"].clone();
        let mut margin = size as u32;
        for i in 0..count {
            args["time"] = json!(start + duration * i as f64 / count as f64);
            let mut result = self
                .editor("capture_frame", &args)
                .with_context(|| format!("Frame {i}"))?;
            if i == 0 {
                args["center"] = result["center"].clone();
                args["span"] = result["span"].clone();
            }
            let (img, space) = frame(&mut result, a, true)?;
            ensure!(
                img.dimensions() == (size as u32, size as u32),
                "Unexpected frame size"
            );
            margin = margin.min(space);
            fs::write(
                dir.join(format!("frame_{i:04}.png")),
                texture::encode(&img)?,
            )?;
        }
        ensure!(
            margin < size as u32,
            "The camera missed the entire animation"
        );
        Ok(
            json!({"frames":count,"fps":fps,"start":start,"duration":duration,"output_seconds":count as f64/fps as f64,
            "size":size,"center":args["center"],"span":args["span"],"distance":args["distance"],"margin":margin}),
        )
    }

    pub fn encode_animation(&self, a: &Value) -> Result<Value> {
        let paths = a["frames"].as_array().context("Expected PNG paths")?;
        let count = paths.len() as u64;
        let fps = a["fps"].as_u64().unwrap_or(25);
        let format = a["format"].as_str().unwrap_or("gif");
        let (max_frames, max_millions) = movie_limits(format);
        ensure!(
            (1..=max_frames).contains(&count) && (1..=50).contains(&fps),
            "Use 1..{max_frames} frames and fps 1..50"
        );
        let backdrop = texture::color(a["background"].as_str().unwrap_or("100f18"))?;
        ensure!(backdrop[3] == 255, "Use an opaque background");
        let dir = tempfile::tempdir()?;
        let mut original = None;
        let mut size = (0, 0);
        let mut pixels = 0;
        for (i, path) in paths.iter().enumerate() {
            let name = path.as_str().context("Expected a relative PNG path")?;
            let mut img = texture::decode(&self.read(name, &["png"])?)?;
            let (w, h) = img.dimensions();
            if let Some(expected) = original {
                ensure!((w, h) == expected, "Frame {i} has a different size");
            } else {
                pixels = count * u64::from(w) * u64::from(h);
                ensure!(
                    pixels <= max_millions * 1_000_000,
                    "Sequence exceeds {max_millions} million pixels"
                );
                original = Some((w, h));
                let width = a["width"].as_u64().unwrap_or(u64::from(w));
                ensure!(
                    width > 0 && width <= u64::from(w),
                    "Width must fit the source"
                );
                let width = width as u32;
                let height = ((h * width + w / 2) / w).max(1);
                if matches!(a["format"].as_str(), Some("both" | "mp4")) {
                    ensure!(
                        width.is_multiple_of(2) && height.is_multiple_of(2),
                        "MP4 requires even dimensions"
                    );
                }
                size = (width, height);
            }
            if img.pixels().any(|p| p[3] != 255) {
                flatten(&mut img, Some(backdrop), None, 1., 0.);
            }
            if size != (w, h) {
                img = image::imageops::resize(
                    &img,
                    size.0,
                    size.1,
                    image::imageops::FilterType::CatmullRom,
                );
            }
            fs::write(
                dir.path().join(format!("frame_{i:04}.png")),
                texture::encode(&img)?,
            )?;
        }
        let seconds = count as f64 / fps as f64;
        let mut report = json!({"frames":count, "fps":fps, "duration":seconds, "output_seconds":seconds,
            "width":size.0, "height":size.1, "source_size":original});
        movie_rate(&mut report, format, count, pixels, fps);
        self.publish_movie(a, dir.path(), report)
    }

    pub fn render_animation(&self, a: &Value) -> Result<Value> {
        let dir = tempfile::tempdir()?;
        let capture = self.editor("begin_capture", a)?;
        let result = self.frames(a, &capture, dir.path());
        let release = self.editor(
            "end_capture",
            &json!({"instance":a["instance"],"token":capture["token"]}),
        );
        let report = result?;
        release.context("Failed to restore Blockbench after capture")?;
        self.publish_movie(a, dir.path(), report)
    }

    pub(crate) fn publish_movie(&self, a: &Value, dir: &Path, mut report: Value) -> Result<Value> {
        let fps = report["fps"].as_u64().context("Missing fps")?;
        let format = a["format"].as_str().unwrap_or("gif");
        let mut files = vec![];
        for kind in ["gif", "mp4"] {
            if format == kind || format == "both" {
                let movie = encode_movie(dir, kind, fps, report["mp4_maxrate_kbps"].as_u64())?;
                files.push((format!("animation.{kind}"), movie));
            }
        }
        let first = fs::read(dir.join("frame_0000.png"))?;
        report["settings"] = a.clone();
        for field in [
            "project", "instance", "revision", "out", "preview", "frames",
        ] {
            report["settings"]
                .as_object_mut()
                .context("Expected settings")?
                .remove(field);
        }
        files.push(("preview.png".into(), first.clone()));
        files.push(("capture.json".into(), json_bytes(&report)?));
        let mut output = self.folder(text(a, "out")?, files)?;
        output["capture"] = report;
        if a["preview"] != false {
            output["png_base64"] = json!(texture::to_b64(&texture::decode(&first)?)?);
        }
        Ok(output)
    }
}
