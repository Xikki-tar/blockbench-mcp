use crate::{
    App,
    server::schema,
    storage::{json_bytes, model_format, text},
    texture,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn validate(name: &str, args: &Value) -> Result<()> {
    let list = schema::catalog();
    let def = list
        .iter()
        .find(|t| t["name"] == name)
        .context("Unknown tool")?;
    let shape = &def["inputSchema"];
    for field in shape["required"].as_array().unwrap() {
        ensure!(
            args.get(field.as_str().unwrap()).is_some(),
            "Missing {field}"
        );
    }
    for (key, value) in args.as_object().context("Expected arguments object")? {
        let d = &shape["properties"][key];
        let ok = match d["type"].as_str() {
            Some("object") => value.is_object(),
            Some("array") => value.is_array(),
            Some("boolean") => value.is_boolean(),
            Some("string") => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            Some("integer") => value.is_u64(),
            Some("number") => value.is_number(),
            _ => bail!("Unknown parameter {key}"),
        };
        ensure!(ok, "Invalid {key}. Expected {}", d["type"]);
        if let Some(choices) = d["enum"].as_array() {
            ensure!(
                choices.contains(value),
                "Unsupported {key}, expected {choices:?}"
            );
        }
    }
    Ok(())
}

impl App {
    pub(crate) fn open(&self, mut args: Value) -> Result<Value> {
        ensure!(
            args.get("source").is_none() || args.get("model").is_none(),
            "Choose source or model"
        );
        if let Some(source) = args["source"].as_str() {
            let model = self.read_geometry(source)?;
            let file_id = self
                .root
                .join(source)
                .components()
                .collect::<std::path::PathBuf>();
            args["file_id"] = json!(file_id);
            args["model"] = model;
        }
        if let Some(doc) = args.get("model") {
            let kind = model_format(doc)?;
            ensure!(
                kind != "java" || doc["elements"].is_array(),
                "Use source for inherited Java models"
            );
            ensure!(
                kind != "animations",
                "Supply the geometry as the model and the animation as animations"
            );
            if let Some(mode) = args["format"].as_str() {
                ensure!(
                    kind == mode || (kind == "geckolib" && mode == "bedrock"),
                    "Model and format disagree"
                );
            } else {
                args["format"] = json!(kind);
            }
        }
        let lit = args.get("emission").is_some();
        ensure!(
            !lit || args.get("texture").is_some(),
            "Emission requires a base texture"
        );
        if let Some(path) = args["texture"].as_str() {
            let bitmap = texture::decode(&self.read(path, &["png"])?)?;
            args["data"] = json!(texture::to_b64(&bitmap)?);
            if let Some(path) = args["emission"].as_str() {
                let glow = texture::decode(&self.read(path, &["png"])?)?;
                ensure!(
                    glow.dimensions() == bitmap.dimensions(),
                    "Emission and texture sizes differ"
                );
                args["emission_data"] = json!(texture::to_b64(&glow)?);
            }
        }
        if let Some(path) = args["animations"].as_str() {
            let clips = self.read_json(path)?;
            ensure!(
                model_format(&clips)? == "animations",
                "Expected animations file"
            );
            args["clips"] = clips;
        }
        let opened = self.editor("project_open", &args)?;
        ensure!(
            !lit || opened["emission"] == true
                || opened["launcher"].is_string()
                || opened["reused"] == true,
            "Update the Blockbench plugin to 0.3.0 to render emission"
        );
        Ok(opened)
    }

    fn export(&self, args: &Value) -> Result<Value> {
        let res = self.editor("export", args)?;
        let model = &res["model"];
        let filename = match model_format(model)? {
            "geckolib" => "model.geo.json",
            "java" => "model.json",
            "bbmodel" => "model.bbmodel",
            _ => bail!("Unsupported model"),
        };
        let mut files = vec![(filename.into(), json_bytes(model)?)];
        if res["animations"]["animations"]
            .as_object()
            .is_some_and(|m| !m.is_empty())
        {
            files.push((
                "model.animation.json".into(),
                json_bytes(&res["animations"])?,
            ));
        }
        if let Some(png) = res["data"].as_str() {
            files.push((
                "texture.png".into(),
                texture::encode(&texture::from_b64(png)?)?,
            ));
        }
        self.folder(text(args, "out")?, files)
    }

    pub fn invoke(&self, name: &str, a: Value) -> Result<Value> {
        validate(name, &a)?;
        let mut result = match name {
            "status" => Ok(self.status()),
            "mesh_build" => self.mesh_build(&a),
            "mesh_check" => self.mesh_check(&a),
            "mesh_render"
                if a.get("camera_path").is_some()
                    || a.get("times").is_some()
                    || a["format"].as_str().is_some_and(|s| s != "png") =>
            {
                self.mesh_movie(&a)
            }
            "mesh_render" => self.mesh_render(&a),
            "mesh_export" => self.mesh_export(&a),
            "plugin_list" | "plugin_info" | "plugin_download" => self.plugin_tool(name, &a),
            "model_read" => {
                let source = text(&a, "source")?;
                let model = if a["resolve_parent"] == true {
                    self.read_geometry(source)?
                } else {
                    self.read_json(source)?
                };
                Ok(json!({"format":model_format(&model)?,"model":model}))
            }
            "model_save" => {
                let path = text(&a, "out")?;
                let kind = model_format(&a["model"])?;
                let ext = if kind == "bbmodel" { "bbmodel" } else { "json" };
                self.write(path, &[ext], &json_bytes(&a["model"])?)?;
                Ok(json!({"format":kind,"file":path}))
            }
            "project_open" => return self.open(a),
            "model_check" => self.model_check(&a),
            "model_snapshot" => self.model_snapshot(&a),
            "motion_check" => self.motion_check(&a),
            "uv_pick" => self.uv_pick(&a),
            "render_offline" => self.render_offline(&a),
            "model_diff" => self.model_diff(&a),
            "collision_check" => self.collision_check(&a),
            "collision_shape" => self.collision_shape(&a),
            "project_copy" => self.project_copy(&a),
            "export" => self.export(&a),
            "uv_check" | "uv_pack" => self.uv_tool(&a, name == "uv_pack"),
            "uv_preview" => self.uv_preview(&a),
            "texture_audit" => self.texture_audit(&a),
            "texture" => self.paint_tool(&a),
            "pixel_convert" => self.convert(&a),
            "animation_check" => self.animation_check(&a),
            "animation_reduce" => self.animation_reduce(&a),
            "animation_sync" => self.animation_sync(&a),
            "encode_animation" => self.encode_animation(&a),
            "render_animation" => self.render_animation(&a),
            "render_frames" => self.render_frames(&a),
            "pose_probe" => self.pose_probe(&a),
            "render" => {
                let mut response = self.editor(name, &a)?;
                let (img, _) = crate::render::sequence::frame(&mut response, &a, false)?;
                let bytes = texture::encode(&img)?;
                if let Some(file) = a["out"].as_str() {
                    self.write(file, &["png"], &bytes)?;
                    response["file"] = json!(file);
                }
                response["png_base64"] = json!(texture::to_b64(&img)?);
                Ok(response)
            }
            "edit" => {
                let batch = a["operations"].as_array().context("Expected operations")?;
                ensure!(
                    (1..=2048).contains(&batch.len()),
                    "Expected 1..2048 operations"
                );
                let mut names = BTreeSet::new();
                for op in batch {
                    if matches!(text(op, "op")?, "cube" | "group") {
                        ensure!(
                            names.insert(text(op, "name")?),
                            "Duplicate new element name"
                        );
                    }
                }
                self.editor(name, &a)
            }
            "playback" => {
                if let Some(time) = a["time"].as_f64() {
                    ensure!(
                        (0.0..=1000.0).contains(&time),
                        "Time outside editor timeline (0..1000 seconds)"
                    );
                }
                self.editor(name, &a)
            }
            "scene" | "history" => self.editor(name, &a),
            _ => bail!("Unknown tool {name}"),
        }?;
        if a["auto_open"].as_bool().unwrap_or(
            self.auto_open
                && matches!(
                    name,
                    "model_save" | "mesh_build" | "project_copy" | "uv_pack"
                ),
        ) {
            self.open_result(name, &a, &mut result);
        }
        Ok(result)
    }
}
