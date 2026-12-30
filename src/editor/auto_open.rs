use crate::{App, storage::text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::ErrorKind,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

fn model_title(path: &Path) -> String {
    let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("model");
    let stem = stem.strip_suffix(".geo").unwrap_or(stem);
    let name = if stem == "model" {
        path.parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .unwrap_or(stem)
    } else {
        stem
    };
    let title: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    match title.trim() {
        "" | "__proto__" | "constructor" | "prototype" => "mcp_model".into(),
        value => value.to_owned(),
    }
}

impl App {
    pub(crate) fn open_result(&self, name: &str, args: &Value, result: &mut Value) {
        if result["format"] == "animations" {
            result["auto_open"] = json!({"status":"skipped","reason":"Standalone animation JSON needs a geometry file."});
            return;
        }
        let source = match name {
            "model_read" => &args["source"],
            "model_save" | "mesh_build" | "project_copy" => &args["out"],
            _ => &result["files"][0],
        };
        let Some(file) = source.as_str() else {
            result["auto_open"] = json!({"status":"failed","error":"Missing model output path"});
            return;
        };
        let path = Path::new(file);
        let mut open = json!({"source":file, "name":model_title(path), "auto_open":true});
        if let Some(instance) = args.get("instance") {
            open["instance"] = instance.clone();
        }
        if let Some(stem) = file.strip_suffix(".json") {
            let stem = stem.strip_suffix(".geo").unwrap_or(stem);
            let pack = Path::new(stem).file_name().is_some_and(|s| s == "model");
            let companion = |suffix: &str, packed: &str| {
                let relative = if pack {
                    path.with_file_name(packed).to_string_lossy().into_owned()
                } else {
                    format!("{stem}{suffix}")
                };
                let exists = match result["files"].as_array() {
                    Some(files) => files.iter().any(|entry| entry == &relative),
                    None => self.root.join(&relative).is_file(),
                };
                exists.then_some(relative)
            };
            let gecko = file.ends_with(".geo.json") || result["format"] == "geckolib";
            let mut texture = companion(".png", "texture.png");
            if gecko {
                if let Some(clips) = companion(".animation.json", "model.animation.json") {
                    open["animations"] = json!(clips);
                }
                if let Some(light) = companion("_light.png", "emission.png") {
                    if pack {
                        texture = companion(".png", "base.png").or(texture);
                    }
                    if texture.is_some() {
                        open["emission"] = json!(light);
                    }
                }
            }
            if let Some(png) = texture {
                open["texture"] = json!(png);
            }
        }
        if matches!(name, "model_save" | "model_read") {
            for key in ["texture", "emission", "animations"] {
                if let Some(value) = args.get(key) {
                    open[key] = value.clone();
                }
            }
        }
        let mut info = json!({"file":file});
        match self.open(open) {
            Ok(state) if state["launcher"].is_string() => {
                info["status"] = json!("launched");
                info["launcher"] = state["launcher"].clone();
            }
            Ok(state) => {
                info["status"] = if state["reused"] == true {
                    json!("reused")
                } else {
                    json!("opened")
                };
                result["editor"] = state;
            }
            Err(error) => {
                info["status"] = json!("failed");
                info["error"] = json!(format!("{error:#}"));
            }
        }
        result["auto_open"] = info;
    }

    pub(crate) fn launch_editor(&self, args: &Value) -> Result<Value> {
        ensure!(
            env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some(),
            "Blockbench is not connected and no graphical display is available"
        );
        let file = text(args, "file_id")?;
        let launch = |program: &str, arguments: &[&str]| {
            Command::new(program)
                .args(arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        };
        let (mut child, launcher) = match launch("blockbench", &[file]) {
            Err(e) if e.kind() == ErrorKind::NotFound => (
                launch(
                    "flatpak",
                    &[
                        "run",
                        "--file-forwarding",
                        "net.blockbench.Blockbench",
                        "@@",
                        file,
                        "@@",
                    ],
                )
                .context("Install Blockbench Desktop or the Blockbench Flatpak")?,
                "flatpak",
            ),
            command => (
                command.context("Could not launch Blockbench")?,
                "blockbench",
            ),
        };
        thread::sleep(Duration::from_millis(150));
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "Blockbench launcher {launcher} exited with {status}"
            );
        } else {
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok(json!({"launcher":launcher}))
    }
}
