use crate::{
    App,
    storage::{json_bytes, text},
    texture,
};
use anyhow::{Context, Result, ensure};
use image::Pixel;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn encode_movie(folder: &Path, kind: &str, fps: u64) -> Result<Vec<u8>> {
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
    Ok(fs::read(folder.join(filename))?)
}

fn flatten(img: &mut image::RgbaImage, background: texture::Pixel) -> u32 {
    let (w, h) = img.dimensions();
    let mut margin = w.min(h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        if p.0[3] > 0 {
            margin = margin.min(x.min(y).min(w - 1 - x).min(h - 1 - y));
        }
        if p.0[3] < 255 {
            let mut opaque = background;
            opaque.blend(p);
            *p = opaque;
        }
    }
    margin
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
        let background = texture::color(a["background"].as_str().unwrap_or("100f18"))?;
        ensure!(background.0[3] == 255, "Use an opaque background");
        let mut args = a.clone();
        args["size"] = json!(size);
        args["token"] = session["token"].clone();
        args["revision"] = session["revision"].clone();
        let mut margin = size as u32;
        for i in 0..count {
            args["time"] = json!(start + duration * i as f64 / count as f64);
            let result = self
                .editor("capture_frame", &args)
                .with_context(|| format!("Frame {i}"))?;
            if i == 0 {
                args["center"] = result["center"].clone();
                args["span"] = result["span"].clone();
            }
            let mut img = texture::from_b64(text(&result, "data")?)?;
            ensure!(
                img.dimensions() == (size as u32, size as u32),
                "Unexpected frame size"
            );
            margin = margin.min(flatten(&mut img, background));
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

    pub fn render_animation(&self, a: &Value) -> Result<Value> {
        let dir = tempfile::tempdir()?;
        let capture = self.editor("begin_capture", a)?;
        let result = self.frames(a, &capture, dir.path());
        let release = self.editor(
            "end_capture",
            &json!({"instance":a["instance"],"token":capture["token"]}),
        );
        let mut report = result?;
        release.context("Failed to restore Blockbench after capture")?;
        let fps = report["fps"].as_u64().context("Missing fps")?;
        let format = a["format"].as_str().unwrap_or("gif");
        let mut files = vec![];
        for kind in ["gif", "mp4"] {
            if format == kind || format == "both" {
                let movie = encode_movie(dir.path(), kind, fps)?;
                files.push((format!("animation.{kind}"), movie));
            }
        }
        let first = fs::read(dir.path().join("frame_0000.png"))?;
        report["settings"] = a.clone();
        for field in ["project", "instance", "revision", "out", "preview"] {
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
