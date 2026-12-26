use serde_json::{Value, json};

fn definition(
    name: &str,
    description: &str,
    fields: Value,
    required: &[&str],
    readonly: bool,
) -> Value {
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":fields,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":readonly,"destructiveHint":!readonly,"openWorldHint":false}})
}

pub fn catalog() -> Vec<Value> {
    let s = json!({"type":"string"});
    let n = json!({"type":"number"});
    let b = json!({"type":"boolean"});
    let i = json!({"type":"integer"});
    let obj = json!({"type":"object"});
    let sequence = json!({"type":"array","items":{"type":"object"}});
    let instance = json!({"type":"integer","description":"Optional window number from status."});
    let project = json!({"type":"string","description":"UUID of active editor tab, returned by scene or project_open."});
    let revision = json!({"type":"integer","description":"Optimistic edit counter from scene. Supply to reject stale operations."});
    let source = json!({"type":"string","description":"Input file relative to workspace."});
    let out = json!({"type":"string","description":"New output path inside workspace. Existing files are never replaced."});
    let overlays = json!({"type":"array","items":s,"maxItems":8,"description":"Names or UUIDs of additional clips to play at the same time as animation, e.g. a separate root motion."});
    let layers = json!({"type":"array","items":{"type":"object","properties":{"source":source,"x":i,"y":i},"required":["source","x","y"],"additionalProperties":false},"minItems":1,"maxItems":64});
    let mut uv = json!({"project":project,"instance":instance,"revision":revision,"source":source,"model":obj,"texture":s,"tolerance":n});
    let mut pack = uv.clone();
    uv["limit"] = i.clone();
    pack["out"] = out.clone();
    pack["animations"] = s.clone();
    pack["density"] = n.clone();
    pack["padding"] = i.clone();
    pack["match_edges"] = b.clone();
    pack["preview"] = b.clone();
    vec![
        definition(
            "status",
            "Find local Blockbench windows, versions, active projects and workspace. No editor needed.",
            json!({}),
            &[],
            true,
        ),
        definition(
            "model_read",
            "Read a workspace Java block, GeckoLib geometry/animation or BBModel as JSON.",
            json!({"source":source}),
            &["source"],
            true,
        ),
        definition(
            "model_save",
            "Save model JSON produced by code to a new .json or .bbmodel file.",
            json!({"out":out,"model":obj}),
            &["model", "out"],
            false,
        ),
        definition(
            "project_open",
            "Open a NEW tab. Supply name/format for an empty scene or source/model to import. texture is a PNG path, animations a GeckoLib JSON path. Optional emission is a same-sized additive PNG for render and render_animation (plugin 0.3.0). Formats are inferred. Colors use RRGGBB[AA].",
            json!({
                "instance":instance,"format":{"type":"string","enum":["java","geckolib","bedrock","free","bbmodel"]},"name":s,"model":obj,"source":source,"texture":s,"emission":s,"animations":s,
                "width":i,"height":i,"background":s
            }),
            &[],
            false,
        ),
        definition(
            "scene",
            "Inspect the active scene. detail=full includes all face UVs. With pose=true world.center and world.axes include the current animated world transform and scaled edge vectors. Use offset/limit for large scenes. Names or UUIDs identify elements.",
            json!({"instance":instance,"project":project,"detail":{"type":"string","enum":["summary","elements","full"]},"limit":i,"offset":i,"pose":b}),
            &[],
            true,
        ),
        definition(
            "edit",
            "One undoable batch, Blockbench XYZ units. Operations: {op:'group',name,origin?,parent?}, {op:'cube',name,from:[x,y,z],to,origin?,rotation?,parent?,faces?}, {op:'update',target,from?,to?,origin?,rotation?,name?,parent?,visible?}, {op:'uv',target,faces:{north:[u,v,u2,v2],east:{uv:[...],rotation:90},down:null,all:[...]}}, {op:'remove',target}, {op:'animation',name,clip:{animation_length,loop,bones}}. Angles in degrees, UV in editor units. Reference earlier operations by name. Use revision from scene.",
            json!({"instance":instance,"project":project,"revision":revision,"operations":sequence,"label":s}),
            &["project", "operations"],
            false,
        ),
        definition(
            "texture",
            "Read/create/paint a PNG or live texture. Use source PNG, width+height+background, or project with optional texture name/UUID. With width and height, layers:[{source,x,y}] copies full PNGs in order before painting, including alpha. Supply operations using op pixel(x,y,color), line(x,y,x2,y2,color), rect(x,y,width,height,color), replace(from,color), fill(color), stamp(x,y,rows:string[],palette:object). Zero based, RRGGBB[AA], unmapped dots skip. For live face editing pass face:{cube:name_or_uuid,side:'north'} and use local coordinates. Shared regions require allow_shared=true to paint. Preview shows the selected face, out saves the entire PNG. preview defaults true.",
            json!({
                "instance":instance,"project":project,"revision":revision,"source":source,"texture":s,"name":s,"width":i,"height":i,"background":s,"layers":layers,"operations":sequence,"face":{"type":"object","properties":{"cube":s,"side":{"type":"string","enum":["north","south","east","west","up","down"]}},"required":["cube","side"],"additionalProperties":false},"allow_shared":b,"preview":b,"out":out
            }),
            &[],
            false,
        ),
        definition(
            "pixel_convert",
            "Run the configured pixel_art_converter_v4.py on a workspace PNG, preserving aspect ratio. Up to six long sides in sizes. Nearest is the default filter. colors is 0 or 2..256. Saves a new folder with PNG variants and metrics. Preview shows the first variant. Check status.converter first.",
            json!({"source":source,"out":out,"sizes":{"type":"array","minItems":1,"maxItems":6,"items":{"type":"integer","minimum":1,"maximum":2048}},
                "filter":{"type":"string","enum":["nearest","adaptive","box","bilinear","bicubic","lanczos"]},"colors":i,"preserve_alpha":b,"preview":b}),
            &["source", "out", "sizes"],
            false,
        ),
        definition(
            "uv_check",
            "Analyze one single-texture Java/Gecko model via source, inline model or live project. With PNG texture also compare pixel colors along shared cube edges. Intentional material transitions can differ. tolerance is relative, default 0.02. limit caps details.",
            uv,
            &[],
            true,
        ),
        definition(
            "uv_pack",
            "Unwrap faces with uniform pixels per unit (density), padding 0..8, into a NEW output folder. Use source, inline model or live project. Pass a texture PNG for nearest-neighbor transfer or omit for checkerboard. Optional match_edges=true copies existing colors to equalize adjacent edges on each cube. This may erase deliberate material transitions. Live animation clips are preserved. For a geometry file you can supply animations JSON. Leaves scene unchanged.",
            pack,
            &["out"],
            false,
        ),
        definition(
            "glow_rig",
            "Add model-space glow and orbiting spark bones to a GeckoLib model. Give geometry source, texture PNG (1 pixel per UV unit), animations JSON, timed animation, bone anchor and radius. Optional mask PNG supplies additive RGB scaled by alpha. Choose a separate rest clip, color and accent RRGGBB, sparks 0..16, gain 0.05..2, edges for rails and joints, pad_y for a fixed rotating light seal. Writes model.geo.json, model.animation.json, base.png, emission.png for additive rendering and texture.png for standalone previews to a fresh folder.",
            json!({"source":source,"texture":s,"animations":s,"bone":s,"animation":s,"rest":s,"radius":n,"sparks":i,"edges":b,"color":s,"accent":s,"gain":n,"mask":s,"pad_y":n,"out":out}),
            &[
                "source",
                "texture",
                "animations",
                "bone",
                "animation",
                "radius",
                "out",
            ],
            false,
        ),
        definition(
            "tesseract_rig",
            "Build a 4D rotation from a GeckoLib wireframe cube. Provide source or inline model. The selected bone (first by default) must have 12 axis-aligned rails, 8 joints and an optional central gem. Reuses the face UVs. Writes a fresh geometry and tesseract_rotate clip in out. period is a full 360-degree turn in seconds, default 7.68. depth defaults to 3, steps to 96.",
            json!({"model":obj,"source":source,"bone":s,"texture":s,"period":n,"depth":n,"steps":i,"out":out}),
            &["out"],
            false,
        ),
        definition(
            "render",
            "Render a square PNG in Blockbench. yaw and pitch in degrees, size 64..1536. Set center:[x,y,z] and span in scene units for fixed framing, or zoom 0.1..8 to fit. distance enables perspective. Optional out saves PNG. ambient 0..1 dims base, gain 0..2 scales emission. With emission the default background is 100f18, otherwise transparent.",
            json!({"instance":instance,"project":project,"revision":revision,"size":i,"yaw":n,"pitch":n,"zoom":n,"center":{"type":"array","minItems":3,"maxItems":3,"items":n},"span":n,"distance":n,"ambient":n,"gain":n,"background":s,"out":out}),
            &["project"],
            false,
        ),
        definition(
            "encode_animation",
            "Encode an ordered array of PNG frames into a looping GIF, MP4, or both with local FFmpeg. No editor required. Keeps rectangular aspect ratios. Supply 1..480 same-size files in the workspace, up to 320 million input pixels, fps 1..50 (default 25). Optional width downscales proportionally. MP4 requires even output dimensions. Background RRGGBB defaults to 100f18. Writes to a new folder.",
            json!({"frames":{"type":"array","items":source,"minItems":1,"maxItems":480},"fps":i,"width":i,"background":s,"format":{"type":"string","enum":["gif","mp4","both"]},"preview":b,"out":out}),
            &["frames", "out"],
            false,
        ),
        definition(
            "render_animation",
            "Render a clip with a fixed camera into a new folder. Requires plugin 0.2.0 and local FFmpeg. Set animation name or UUID, seconds start/duration, fps 1..50, even size 64..1024, format gif/mp4/both, background RRGGBB, ambient 0..1 and emission gain 0..2. Optional center XYZ, span and perspective distance in scene units. At most 480 frames, 110 million pixels. Margin 0 suggests clipping. Restores timeline and editor mode.",
            json!({"instance":instance,"project":project,"revision":revision,"animation":s,"overlays":overlays,"start":n,"duration":n,"fps":i,"size":i,"yaw":n,"pitch":n,"zoom":n,
                "center":{"type":"array","minItems":3,"maxItems":3,"items":n},"span":n,"distance":n,"ambient":n,"gain":n,"background":s,"format":{"type":"string","enum":["gif","mp4","both"]},"preview":b,"out":out}),
            &["project", "animation", "out"],
            false,
        ),
        definition(
            "playback",
            "Choose a clip by name and seek to time in seconds, play it, pause, or return to edit mode. Then call render.",
            json!({"instance":instance,"project":project,"revision":revision,"animation":s,"overlays":overlays,"time":n,"mode":{"type":"string","enum":["seek","play","pause","stop"]}}),
            &["project", "mode"],
            false,
        ),
        definition(
            "history",
            "Undo or redo one editor action in the active tab. Verify the current revision first.",
            json!({"instance":instance,"project":project,"revision":revision,"direction":{"type":"string","enum":["undo","redo"]}}),
            &["project", "direction", "revision"],
            false,
        ),
        definition(
            "export",
            "Save a fresh output folder containing the selected PNG and BBModel or native Java/GeckoLib model with animations. Native export supports single-texture cuboids. texture selects a texture by name/UUID.",
            json!({"instance":instance,"project":project,"revision":revision,"out":out,"texture":s,"format":{"type":"string","enum":["native","bbmodel"]}}),
            &["project", "out"],
            false,
        ),
    ]
}
