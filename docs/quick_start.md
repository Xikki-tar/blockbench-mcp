# Blockbench MCP

[Русская документация](guide.md) · [Blockbench plugin](../plugin/blockbench_mcp.js) · [Python example](../scripts/examples/copper_orbit.py)

Build and animate cube models, paint textures and inspect UVs from an MCP client, a Python script or the command line. The Rust server uses stdio for MCP and a local Unix socket for Blockbench Desktop. File tools work with the editor closed.

| Copper Orbit | 4D rotation | Emission and sparks | Tilting shield |
| :---: | :---: | :---: | :---: |
| ![Animated turquoise frame and crystal](media/copper_orbit.gif) | ![A rotating tesseract with copper joints](media/tesseract.gif) | ![Glowing crystal and moving sparks](media/glow.gif) | ![A spinning shell with a figure-eight axis path](media/rotating_shield.gif) |

## Run the offline example

On Linux, open the repository root and build with Rust 1.90 or later. Skip the build commands if you have the prebuilt Linux x86_64 archive.

```sh
cargo build --release --locked
install -Dm755 target/release/blockbench_mcp bin/blockbench_mcp
```

Check the UVs of the [included model](../workspace/copper_orbit/native/model.geo.json).

```sh
./bin/blockbench_mcp --workspace workspace call uv_check '{"source":"copper_orbit/native/model.geo.json","texture":"copper_orbit/native/texture.png","limit":8}'
```

Expect 198 faces, 300 checked edges and zero stretched faces. The gallery effects run as separate Python 3.10+ scripts. Build the optional Cargo example once from the repository root, then turn the outer frame into the tesseract shown above. Pass JSON as an argument or on stdin. Use `--workspace` to select a directory and `"auto_open":true` to open the result in Blockbench.

```sh
cargo build --release --locked --example effects
python3 scripts/effects/tesseract.py '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","period":5,"steps":96,"depth":3,"out":"hyper_orbit"}'
```

The output directory `workspace/hyper_orbit` contains the geometry, animation and texture. All tool paths are relative to the selected workspace. Use a fresh output name each time. Run `./bin/blockbench_mcp tools` to see all 39 tools and their input schemas.

To leave a gap in one rail and add a flickering bridge to another, pass `breaks` to the same tool. Each edge ID from 0 to 31 may appear once. The two fractions are measured along the local rail. The square UV tiles use `[u, v, side]`.

```sh
python3 scripts/effects/tesseract.py '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","breaks":[{"edge":1,"start":0.25,"end":0.75,"cap":[25,1,4]},{"edge":22,"start":0.25,"end":0.75,"cap":[25,1,4],"bridge":[25,1,1]}],"out":"broken_orbit"}'
```

For a hesitation or brief reversal, use `phase_degrees` with `steps + 1` equally spaced samples. Start at 0°, finish at 360° and keep adjacent values within 15° of each other. The same angles drive the projection and rotation.

## Render and inspect without the editor

Version 0.15.0 supports static or animated cube models in `render_offline`. Try [the offline Python example](../scripts/examples/offline.py) with the bundled project.

```sh
python3 scripts/examples/offline.py orbit_inspection --movie
```

Omit `--movie` to skip FFmpeg. The example saves a checked snapshot, renders a frame, finds the copper rivet at pixel `[222,155]`, adds a highlight to a new atlas and reports which faces use the changed pixel. It also checks for collisions and measures the animation loop.

To compare unpainted shapes, add `clay="c9cbd6"` to a render request. Cubes without faces and visible Java or BBModel sides without a material use that colour. Assigned surfaces still use their atlas. Hidden sides stay hidden. The renderer adds soft contact shadows based on visible depth to shaded clay surfaces. A clay hit in `uv_pick` reports `kind="clay"` and the surface position without a texel or swatch. See the [two-cube example](guide.md#как-показать-модель-до-покраски).

| First render | Selected texel | New atlas |
| :---: | :---: | :---: |
| ![Copper cube](media/offline_before.png) | ![Highlighted atlas pixel](media/offline_pixel.png) | ![A brighter rivet](media/offline_after.png) |

```python
from scripts.blockbench import Blockbench

with Blockbench("workspace") as bb:
    bb.call("status")
    project = "copper_orbit/project/model.bbmodel"
    frame = bb.call("render_offline", source=project, animation="orbit", time=0.5,
                    size=384, samples=3, distance=62, span=24, yaw=32, pitch=27,
                    out="orbit_still.png", preview=False)
    trace = bb.call("uv_pick", **frame["view"], x=222, y=155, preview=True)
    print(trace["hit"]["cube"], trace["hit"]["face"], trace["hit"]["texel"])
    movie = bb.call("render_offline", source=project, animation="orbit", size=384,
                    samples=2, yaw=32, pitch=27, fps=25, format="mp4",
                    out="orbit_movie", preview=False)
    print(movie["files"])
```

- A GeckoLib model needs a PNG in `texture`. Pass `animations` and an `animation` name for a clip. Cube BBModels can use their single embedded PNG and a named embedded clip. Java block models are static and can inherit from local parents. The renderer accepts numeric linear or stepped tracks, local Euler rotation, translation and scale. Meshes, expressions, controllers and quaternion interpolation are outside the offline renderer.
- Optional `emission` is a second PNG with the same dimensions. Give the unlit atlas as `texture`. Opaque surfaces hide more distant lights. Each glass sample is sorted by depth. Lighting can differ from the editor or game.
- `bones` restricts the render to named groups with their own cubes. Parent transforms still apply. `center` uses Blockbench coordinates, `span` is the width at the target, and `distance` enables perspective. The default fit uses the first pose. Use `samples=2` for four subpixel samples. Output is square with a side of 64–1536 pixels, 1–4 samples per axis and a maximum internal side of 4608.
- `uv_pick` reuses a single frame's `view`. Pixel indices start at the upper left. The result includes a JSON path, cube index, world point, UV in model units and integer PNG texel. `hit` is null on the background. `layers` includes transparent surfaces down to the first opaque one. `sample=[sx,sy]` selects a specific subpixel. The optional preview is a magnified atlas patch.
- Choose `format="frames"` for ordered PNG paths, or `gif`, `mp4`, `both` for FFmpeg. Use `start` and `duration` or explicit `times`. The last pose of a full loop is excluded. Optional `camera_path` has one object per frame. `workers` accepts 1–8. MP4 and PNG sequences accept up to 1920 frames and 1440 million pixels. GIF and both formats together allow 960 frames and 320 million pixels. The total including supersampling cannot exceed six billion samples.
- Set `checkpoint` to a separate fresh folder to keep checksummed PNGs for interrupted jobs. Repeat the request with `resume=True`. Limit each batch using `max_new`. Only a finished job publishes `out`. Check `capture.complete`, `captured`, `reused`, `remaining`, `margin`, `blank_frames` and `edge_frames`. Source edits or different camera settings require a fresh checkpoint.
- `texture_audit` checks alpha coverage, shared texels, density and clipping. Add a `reference` PNG to locate affected faces. `model_diff` compares same-format models and optionally returns a changed-texel mask. BBModel comparison includes hidden cubes, one embedded non-layered PNG and named bone animation tracks.
- `collision_check` finds intersections, coplanar faces and gaps. `motion_check` measures motion and attachment drift on sampled clip poses. Intended overlaps can appear in the report. Events between samples can be missed.
- `collision_shape` samples a cube model, a closed Free BBModel with `mesh=true`, or a list of capsules. The default 16-unit cube yields a 32³ occupancy grid. Decode `bits` as Base64, least significant bit first, with X varying fastest, then Y and Z. Use `sheet_thickness` for zero-depth cube faces.
- `model_snapshot` supports `mode="create"`, `"verify"` and `"restore"`. Give a model path and optional texture, emission, animation and project files for creation. Pass the snapshot folder as `source` to verify or restore. Restoration requires a fresh output folder. Embedded file references are preserved without being followed.

## Render a mixed Free project

Version 0.18.0 supports meshes and per-face cubes together in a Free BBModel with one atlas. For a project named `machine.bbmodel` with an embedded clip named `spin` lasting at least one second, run the following command.

```sh
./bin/blockbench_mcp --workspace workspace call mesh_render '{"source":"machine.bbmodel","animation":"spin","times":[0,0.5,1],"camera_path":[{"yaw":10},{"yaw":15},{"yaw":20}],"center":[0,40,0],"span":100,"translucent":true,"lighting":"faceted","format":"frames","out":"spin_frames"}'
```

Use `time` for one pose or `times` for an ordered sequence. If both `times` and `camera_path` are present they need the same length. Local position, Euler rotation and scale keys support linear and step interpolation. A fixed camera can use `times` alone. Remove both the clip and timestamps to use the rest pose.

Set `texture` and `emission` to equal-sized PNGs with `translucent=true` and `additive=true` for lights behind glass. Fully transparent base pixels can emit light. Opaque geometry occludes the light behind it. Use `crop` on a `texture` layer to select a source rectangle in pixels, ordered as left, top, width and height. Static `mesh_check` and `mesh_export` also accept mixed scenes.

## Export a static NeoForge block

```sh
./bin/blockbench_mcp --workspace workspace call mesh_export '{"source":"machine.bbmodel","out":"machine_pack","neoforge_block":"my_mod:machine"}'
```

Use one combined atlas and a new output folder. The exporter writes six files under `machine_pack/assets/my_mod` for NeoForge 1.21.1. The OBJ uses 16 model units per block and preserves the origin. Copy the assets into your mod's resources and register the block and its item under the same identifier. The default blockstate has one variant. Custom facing or assembly states belong in the mod's blockstate file.

## Inspect a single bone

Use `uv_preview` to [view the outer frame](media/uv_preview.png) from an angle. For an exact comparison, change the input atlas and output name while keeping the camera settings.

```sh
./bin/blockbench_mcp --workspace workspace call uv_preview '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","size":384,"yaw":32,"pitch":27,"out":"frame_preview.png","preview":false}'
```

The orthographic view defaults to the south face. Set `yaw=90` to view the east face or `pitch=90` for the top. Optional `center=[x,y,z]` and `span` use local Blockbench coordinates and model units. The image size ranges from 64 to 1536 pixels. Use a hex RGB or RGBA value for `background`.

The preview draws the selected bone's own cubes with local pivot rotations and inflation. It skips bone transforms, child groups and animation. Faces use fixed shading and a cutout threshold of 128. Use a combined atlas for emissive details. This tool runs entirely offline, even with `--auto-open`.

## Java model variants

Use `model_save` to store a model with a parent such as `{"parent":"example:block/frame","textures":{"0":"example:block/blue"}}`. Put both files under the same local `assets/<namespace>/models` tree. The frame in this example uses `#0` on its faces.

Use `model_read` with `resolve_parent=true` to inspect the combined model. The default read preserves the original JSON. For `project_open`, `uv_check` and `uv_pack`, pass the child file as `source` and provide the atlas PNG in `texture`. Parent lookup stops at the first local model with an elements array, up to 16 parent files. The server never fetches missing assets.

## Browse and download plugins

Use the [official Blockbench catalog](https://github.com/JannisX11/blockbench-plugins) with HTTPS-enabled curl. Listing installed plugins stays local.

```sh
./bin/blockbench_mcp --workspace workspace call plugin_list '{"scope":"installed"}'
./bin/blockbench_mcp --workspace workspace call plugin_list '{"query":"animation","limit":8,"blockbench_version":"5.1.3","compatible_only":true}'
./bin/blockbench_mcp --workspace workspace call plugin_info '{"id":"geckolib"}'
./bin/blockbench_mcp --workspace workspace call plugin_download '{"id":"geckolib","out":"plugins/geckolib"}'
```

The store snapshot is cached in memory for ten minutes. Pass `refresh=true` to refresh it. Use `next_offset` as `offset` for another page. Compatibility checks use the declared desktop version range. To require the same release, copy `version` and `catalog_revision` from the plugin details into the download request.

Check `available` for the presence of the JS file at that revision. Missing scripts stay visible with `available=false`. When the file index is unavailable, the value is `null` and downloads can still use the standard plugin path.

Downloads create a new directory with the original JS filename and a `metadata.json` containing the source URL and SHA-256. They never install or run the script. Review it before using **Plugins → Load Plugin from File**. For live versions and enabled state, reload the 0.7.0 bridge using **F → Reload Plugins**. A `profile` response is a partial local file list.

## Open results in Blockbench

Add `--auto-open` before `serve` or `call`, or use `Blockbench(auto_open=True)` in Python. This shows results from `model_save`, `mesh_build`, `project_copy` and `uv_pack`. Set `auto_open=false` for intermediate files. Reads and exports require an explicit opt-in.

```sh
./bin/blockbench_mcp --workspace workspace call model_read '{"source":"copper_orbit/native/model.geo.json","auto_open":true}'
```

With the bridge connected, the server attaches companion textures, emission and animation files. Plugin 0.6.0 or later reuses an existing tab by file path, preserving edits. Check `auto_open.status` for `opened` or `reused` and use the returned `editor` state. Python binds that tab automatically. Use `project_open` for a fresh copy.

When no plugin is available and no window was targeted, the server can launch Blockbench or the Flatpak with the model path. A `launched` result does not confirm import or companion files. On `failed`, check `auto_open.error`. Saved outputs remain available. A standalone animation returns `skipped`.

## Encode game captures

Version 0.4.0 adds offline encoding with FFmpeg. Pass an ordered list of same-sized PNGs in the workspace. The server keeps their aspect ratio. An optional `width` scales them down. Both output dimensions must be even for MP4. GIFs loop indefinitely.

```sh
./bin/blockbench_mcp --workspace workspace call encode_animation '{"frames":["frames/000.png","frames/001.png"],"fps":25,"format":"both","preview":false,"out":"movie"}'
```

## Add glow to the model

Run this after the previous example. It adds light planes to the moving bones, a pulsing core and orbiting sparks. The original UV coordinates stay in place.

```sh
python3 scripts/effects/glow.py '{"source":"hyper_orbit/model.geo.json","texture":"hyper_orbit/texture.png","animations":"hyper_orbit/model.animation.json","bone":"outer","animation":"tesseract_rotate","radius":6,"sparks":6,"edges":true,"color":"148aff","accent":"56ffe7","gain":0.93,"out":"luminous"}'
```

Open `luminous/model.geo.json` and `luminous/model.animation.json` with `texture.png` for an approximate single-texture preview. For an additive in-game effect, draw `base.png` with alpha cutout, then draw the same pose with `emission.png`, additive RGB blending, depth testing and depth writes disabled. The game renderer must support that second pass.

For MCP snapshots and movies, use plugin 0.3.0 or later and pass `texture="luminous/base.png", emission="luminous/emission.png"` to `bb.open_project`. Set `ambient` between 0 and 1 and `gain` between 0 and 2 in `bb.render` or `bb.render_animation`. The extra map stays in memory for the current tab. Keep both PNG files for future sessions.

## Build a transparent shield

Use the offline `geodesic_shell.py` command to create a GeckoLib model and three texture maps in a fresh directory.

```sh
python3 scripts/effects/geodesic_shell.py '{"radius":23.75,"detail":1,"strut":0.36,"center":[0,76,0],"glass":0.052,"color":"9478dc","accent":"acdeff","out":"shield"}'
```

The center uses GeckoLib XYZ coordinates. Radius and strut width use model units. Choose `detail=0` for 20 triangles or `detail=1` for 80. Set `glass=0` for an open frame. Load `shield/model.geo.json` with `texture.png` for editing. For renders, use `base.png` with `emission.png`. Plugin 0.10.0 keeps light visible through partially transparent panels on a single atlas and adjusts perspective clipping to the scene bounds.

Use `"color":"a0a0a0","frame_color":"000000"` for gray glass with opaque black struts and joints. The optional `frame_color` setting in 0.17.0 leaves the frame unlit. Omit it to keep the original glowing struts and accented joints.

Add `"spin_period":15.36` to write a looping `shield_spin` clip to `model.animation.json`. The duration in seconds can range from 0.1 to 600. The default spin axis is vertical. Add `"spin_tilt":27` for a figure-eight axis path with 27° of pitch and 18° of roll. The parent bone inclines the axis while `shield_rotor` makes a full turn around it. The tilt can range from 0° to 60°.

Use `"contact_angle":36,"contact_color":"8231ed"` to add a curved contact patch facing +Z. This option works with or without rotation. The angular radius can range from 5 to 60 degrees. The default contact color comes from `color`, independently of `frame_color`. The patch extends the 128×64 atlas to 128×384 without moving the original UVs. The separate `shield_contact` bone stays fixed during rotation. Parent copies to your emitters and scale each from a tiny spot to its full size to animate a beam hitting the shield.

## Combine and check loops

Use `animation_sync` for two looping numeric GeckoLib animations with compatible channels and periods. This example combines the included four-second `orbit` clip with an eight-second shield rotation. Playback requires a model containing the bones of both clips. This command handles only the animation tracks.

```sh
python3 scripts/effects/geodesic_shell.py '{"radius":12,"spin_period":8,"spin_tilt":27,"out":"orbit_shell"}'
./bin/blockbench_mcp --workspace workspace call animation_sync '{"source":"copper_orbit/native/model.animation.json","animation":"orbit","overlay":"orbit_shell/model.animation.json","clip":"shield_spin","out":"combined.animation.json"}'
./bin/blockbench_mcp --workspace workspace call animation_check '{"source":"combined.animation.json","animation":"orbit","limit":8}'
```

The longer period must be an integer multiple of the shorter period. Each track needs explicit numeric keys at time zero and at the end. Rotations accumulate across repeats. `animation_check` compares endpoint poses modulo full turns and checks times, values and loop settings. Its report includes `ok`, `issue_count` and sample `issues`. It does not evaluate MoLang expressions.

For long recordings, `encode_animation` accepts up to 1920 equal-sized frames and 1440 million input pixels with `format="mp4"`. It caps the bitrate of longer recordings to target a file no larger than 32 MiB. GIF and combined exports have limits of 960 frames and 320 million input pixels.

## Connect the editor

1. Load [blockbench_mcp.js](../plugin/blockbench_mcp.js) from its permanent location in Blockbench Desktop on Linux. The plugin needs access to its `bb_mcp` socket directory and the `net` module. Tested with Blockbench 5.1.3, including Flatpak.
2. Enable GeckoLib Animation Utils to open the [editable project](../workspace/copper_orbit/project/model.bbmodel) in its original format. You can also import the [geometry](../workspace/copper_orbit/native/model.geo.json) with the [texture](../workspace/copper_orbit/native/texture.png) and [animation](../workspace/copper_orbit/native/model.animation.json).
3. Confirm that `connected` is `true` and run the Python example with Python 3.10 or later. It opens a new tab and writes the result to `workspace/my_orbit`.

```sh
./bin/blockbench_mcp --workspace workspace call status '{}'
python3 scripts/examples/copper_orbit.py my_orbit
```

If several editor windows are open, pass `--instance` and the number from `status` to the example. Use the Blockbench Tools menu to disconnect the plugin. Local processes under your user account can interact with the editor while it is connected.

## Check a rig and capture a camera path

Use the `orbit_shell` folder created above. Run these commands from the repository root. The first checks the geometry, bone hierarchy, animation targets and texture maps. The second saves a separate copy of the animation with fewer linear keys. The third scales a BBModel, including its pivots and numeric position keys, while preserving UV coordinates.

```sh
./bin/blockbench_mcp --workspace workspace call model_check '{"source":"orbit_shell/model.geo.json","animations":"orbit_shell/model.animation.json","texture":"orbit_shell/base.png","emission":"orbit_shell/emission.png"}'
./bin/blockbench_mcp --workspace workspace call animation_reduce '{"source":"orbit_shell/model.animation.json","animation":"shield_spin","rotation":0.05,"preserve":["shield_rotor"],"out":"preview.animation.json"}'
./bin/blockbench_mcp --workspace workspace call project_copy '{"source":"copper_orbit/project/model.bbmodel","out":"half_orbit.bbmodel","name":"half_orbit","scale":0.5,"visible_box":[2,2,0.25]}'
```

`animation_reduce` accepts per-axis error bounds for local `position` in model units, `rotation` in degrees and `scale` as a factor. Omitted channels, names in `preserve`, other clips and nonlinear tracks remain intact. Measure joints in world space with `pose_probe` after simplifying a hierarchy.

With Blockbench connected and FFmpeg installed, run the following Python example from the repository root. It measures the radius at five timestamps and records a full turn. The final pose is used for testing only, so the video loops without a repeated first frame.

```python
from math import cos, tau
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    files = dict(source="orbit_shell/model.geo.json", animations="orbit_shell/model.animation.json",
                 texture="orbit_shell/base.png", emission="orbit_shell/emission.png")
    check = bb.call("model_check", **files)
    assert check["ok"], check["issues"]
    bb.open_project(name="orbit_probe", **files)
    probe = bb.live("pose_probe", animation="shield_spin", times=[0, 2, 4, 6, 8],
                    points=[dict(position=[0, 0, 0]), dict(target="node_0")],
                    pairs=[dict(a=0, b=1, distance=12, tolerance=0.001)])
    assert probe["ok"], probe["pairs"]
    times = [i / 25 for i in range(200)]
    path = [dict(yaw=35 - 12 * cos(tau * t / 8)) for t in times]
    capture = bb.live("render_frames", animation="shield_spin", out="orbit_frames",
                      times=times, camera_path=path, center=[0, 0, 0], span=30,
                      size=384, pitch=22, distance=72, background="100e1b")
    bb.call("encode_animation", frames=capture["frames"], format="mp4",
            out="orbit_video", fps=25, preview=False)
```

Each probe target is a unique name or UUID. The optional `offset` gives fractions of a cube's local edges, from −0.5 to 0.5 relative to its center. Pairs use zero-based indices. Plugin 0.12.0 supports group pivots and selective sampling. Cube sampling was also tested with plugin 0.9.0 and requires a visible cube in that version. Blockbench 5.1.3 has a timeline range of 0–1000 seconds. Use `samples=False` with pairs to return just the distance summaries.

`render_frames` supports up to 1920 square PNGs and 1440 million total pixels. Each entry in `camera_path` may override `yaw`, `pitch`, `center`, `span` or `distance` for one frame. Omit the list for a fixed camera. The tool restores the timeline after capture. Plugin 0.12.0 also restores the selected animator and keyframes. Use `bb.live("scene", detail="summary")` to read `mode` and `timeline` without seeking or pausing. If recording stops after the first frame, keep the same project and revision active and submit the original request with `resume=True`. The request is available under `request` in `orbit_frames/capture.json`. The server verifies existing files and fills gaps. Use a fresh directory after changing the scene or camera path.

## Connect an MCP client

For Codex, run this once from the repository root, then start a new session.

```sh
codex mcp add blockbench -- "$PWD/bin/blockbench_mcp" --workspace "$PWD/workspace"
```

For other stdio clients, use the absolute path to `bin/blockbench_mcp` as the command. Pass `--workspace` and the absolute path to the existing `workspace` directory as two arguments.

Try asking the client to open `copper_orbit/project/model.bbmodel` in a new tab, check the UVs, then render the `orbit` clip at 0 and 0.5 seconds with the same camera.

## Optional dependencies

- `render_animation` uses FFmpeg for GIF and MP4 output. MP4 requires libx264.
- Since 0.5.0 the server embeds [pixel_art_converter_v4.py](../scripts/pixel_art_converter_v4.py) at build time. For `pixel_convert`, check that `python3 -I -c 'from PIL.Image import Resampling'` succeeds. NumPy is optional. No editor or external script path is required.
- `status.converter_source` is `bundled` by default. A trusted absolute path supplied with `--converter` at startup switches it to `external`. Remove that option to restore the bundled script. `status.converter` checks script availability only. Rebuild the binary after changing the bundled source.
- Run `cargo test --locked` and `BB_BIN="$PWD/bin/blockbench_mcp" python3 -B -m unittest discover -s tests -p 'test_*.py'` for offline tests. The [live tests](../tests/live.py) open several new tabs. Use a dedicated test window and set `BB_SOCKET` to its socket path.
