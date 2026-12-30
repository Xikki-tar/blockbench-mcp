use crate::{
    App,
    mesh::MotionScene,
    mesh::mesh_render::render,
    render::offline::encode_frame,
    render::sequence::{movie_limits, movie_rate},
    storage::{json_bytes, text},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{fs, path::Path, thread};

pub(crate) fn sample_time(args: &Value, value: Option<&Value>) -> Result<f64> {
    let Some(value) = value else { return Ok(0.) };
    ensure!(
        args["animation"].is_string(),
        "Mesh timestamps require an embedded animation"
    );
    value
        .as_f64()
        .filter(|v| (0.0..=1000.).contains(v))
        .context("Expected mesh time in 0..1000")
}

fn mesh_views(args: &Value, count: usize) -> Result<Vec<Value>> {
    let mut defaults = args.as_object().context("Expected mesh settings")?.clone();
    defaults.remove("camera_path");
    defaults.remove("times");
    let mut views = Vec::with_capacity(count);
    let fixed = json!({});
    for index in 0..count {
        let camera = args.get("camera_path").map_or(&fixed, |path| &path[index]);
        let mut view = defaults.clone();
        let mark = args
            .get("times")
            .map(|list| &list[index])
            .or_else(|| args.get("time"));
        view.insert("time".into(), json!(sample_time(args, mark)?));
        for (key, value) in camera
            .as_object()
            .with_context(|| format!("Expected camera {index}"))?
        {
            ensure!(
                matches!(
                    key.as_str(),
                    "yaw" | "pitch" | "center" | "span" | "distance"
                ),
                "Unknown camera setting {key}"
            );
            if key != "center" {
                ensure!(
                    value.is_number(),
                    "Expected numeric {key} in camera {index}"
                );
            }
            view.insert(key.clone(), value.clone());
        }
        let view = Value::Object(view);
        crate::render::render_frames::validate_camera(&view)?;
        views.push(view);
    }
    Ok(views)
}

fn capture_mesh(
    scene: &MotionScene,
    views: &[Value],
    workers: usize,
    dir: &Path,
) -> Result<Vec<Option<u32>>> {
    thread::scope(|ctx| {
        let mut pool = Vec::new();
        for offset in 0..workers {
            pool.push(ctx.spawn(move || -> Result<Vec<(usize, Option<u32>)>> {
                let mut results = Vec::new();
                for index in (offset..views.len()).step_by(workers) {
                    let pose = scene
                        .pose(
                            views[index]["time"]
                                .as_f64()
                                .context("Missing frame time")?,
                        )
                        .with_context(|| format!("Pose {index}"))?;
                    let (image, margin) =
                        render(&pose, &views[index]).with_context(|| format!("Frame {index}"))?;
                    fs::write(
                        dir.join(format!("frame_{index:04}.png")),
                        encode_frame(&image)?,
                    )?;
                    results.push((index, margin));
                }
                Ok(results)
            }));
        }
        let mut margins = vec![None; views.len()];
        for task in pool {
            for (index, margin) in task
                .join()
                .map_err(|_| anyhow::anyhow!("Mesh worker panicked"))??
            {
                margins[index] = margin;
            }
        }
        Ok(margins)
    })
}

impl App {
    pub(crate) fn mesh_movie(&self, args: &Value) -> Result<Value> {
        let path = args
            .get("camera_path")
            .map(|v| v.as_array().context("Expected camera_path array"))
            .transpose()?;
        let times = args
            .get("times")
            .map(|v| v.as_array().context("Expected times array"))
            .transpose()?;
        ensure!(
            times.is_none() || args.get("time").is_none(),
            "Choose time or times"
        );
        if let (Some(cameras), Some(marks)) = (path, times) {
            ensure!(
                cameras.len() == marks.len(),
                "One camera per timestamp is required"
            );
        }
        let format = args["format"].as_str().unwrap_or("frames");
        ensure!(
            format != "png",
            "Use a sequence format for camera_path or times"
        );
        let (max_frames, max_millions) = movie_limits(format);
        let count = path
            .or(times)
            .context("A mesh sequence needs camera_path or times")?
            .len() as u64;
        ensure!(
            (1..=max_frames).contains(&count),
            "Expected 1..{max_frames} mesh frames"
        );
        let fps = args["fps"].as_u64().unwrap_or(25);
        let size = args["size"].as_u64().unwrap_or(512);
        let samples = args["samples"].as_u64().unwrap_or(1);
        let parallel = thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4);
        let workers = args["workers"].as_u64().unwrap_or(parallel as u64);
        ensure!(
            (1..=50).contains(&fps) && (1..=8).contains(&workers),
            "Use fps 1..50 and workers 1..8"
        );
        ensure!(
            (64..=1536).contains(&size) && (1..=4).contains(&samples) && size * samples <= 4608,
            "Invalid mesh image dimensions"
        );
        ensure!(
            size.is_multiple_of(2) || !matches!(format, "mp4" | "both"),
            "MP4 requires an even size"
        );
        let pixels = count * size * size;
        ensure!(
            pixels <= max_millions * 1_000_000 && pixels * samples * samples <= 6_000_000_000,
            "Mesh movie exceeds pixel limit"
        );
        let out = text(args, "out")?;
        let dest = self.path(out, &[], true)?;
        ensure!(
            !dest.exists(),
            "Output already exists. Choose a new folder."
        );
        let views = mesh_views(args, count as usize)?;
        let scene = MotionScene::read(self, args)?;
        if let Some(end) = scene.duration() {
            ensure!(
                views
                    .iter()
                    .all(|v| v["time"].as_f64().is_some_and(|t| t <= end + 1e-8)),
                "Mesh frame outside animation"
            );
        }
        let mesh_count = scene.mesh_count();
        let temp = tempfile::tempdir_in(dest.parent().context("Expected folder parent")?)?;
        let workers = workers.min(count) as usize;
        let margins = capture_mesh(&scene, &views, workers, temp.path())?;
        let mut blank = Vec::new();
        let mut edge = Vec::new();
        for (i, margin) in margins.iter().enumerate() {
            match margin {
                None => blank.push(i),
                Some(0) => edge.push(i),
                _ => (),
            }
        }
        let duration = count as f64 / fps as f64;
        let mut report = json!({"frames":count, "captured":count, "complete":true, "remaining":0,
            "fps":fps,"duration":duration,"output_seconds":duration,"width":size,"height":size,"workers":workers,
            "meshes":mesh_count,"format":"mesh","margin":margins.iter().flatten().min(),
            "blank_frames":blank,"edge_frames":edge});
        if let Some(clip) = args.get("animation") {
            report["animation"] = clip.clone();
            report["clip_length"] = json!(scene.duration());
        }
        if format != "frames" {
            movie_rate(&mut report, format, count, pixels, fps);
            return self.publish_movie(args, temp.path(), report);
        }
        let frames: Vec<_> = (0..count)
            .map(|i| format!("{out}/frame_{i:04}.png"))
            .collect();
        let mut files = frames.clone();
        let mut settings = args.clone();
        settings.as_object_mut().unwrap().remove("out");
        report["settings"] = settings;
        fs::write(temp.path().join("capture.json"), json_bytes(&report)?)?;
        files.push(format!("{out}/capture.json"));
        let preview = if args["preview"] == true {
            Some(STANDARD.encode(fs::read(temp.path().join("frame_0000.png"))?))
        } else {
            None
        };
        let mut result = self.finish_folder(temp, &dest, files)?;
        result["capture"] = report;
        result["frames"] = json!(frames);
        if let Some(data) = preview {
            result["png_base64"] = json!(data);
        }
        Ok(result)
    }
}
