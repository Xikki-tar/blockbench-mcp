# Blockbench MCP guide

[Home](../README.md) · [Tool reference](#tool-reference)

[Quick start](quick_start.md) · [Plugin](../plugin/blockbench_mcp.js) · [Python example](../scripts/examples/copper_orbit.py)

Blockbench MCP is a local server for building cube models, painting pixel textures, checking UVs and recording GIFs and MP4s. The Rust server communicates with MCP clients over stdio and with Blockbench Desktop over a Unix socket. You can work with files directly from the command line.

| Copper Orbit | Rotating tesseract | Glow and sparks | Tilting shield |
| :---: | :---: | :---: | :---: |
| ![A turquoise frame rotating around a crystal](media/copper_orbit.gif) | ![A tesseract projected from the same copper frame](media/tesseract.gif) | ![A glowing crystal and orbiting sparks](media/glow.gif) | ![The spinning shield axis traces a figure eight](media/rotating_shield.gif) |

The first three animations were captured in Blockbench using `render_animation`. First, `tesseract.py` turned the Copper Orbit frame into a projection of a four-dimensional cube. Then `glow.py` added luminous parts and animated sparks. The fourth example combines `geodesic_shell.py`, `render_frames` and `encode_animation`. [See how to verify the radius and animate the camera](#check-a-model-and-record-with-a-moving-camera).

[Copper Orbit project](../workspace/copper_orbit/project/model.bbmodel) · [GeckoLib geometry](../workspace/copper_orbit/native/model.geo.json) · [Animation clip](../workspace/copper_orbit/native/model.animation.json) · [32 × 32 atlas](../workspace/copper_orbit/native/texture.png)

<details>
<summary>Table of contents</summary>

- [Quick start](#quick-start)
- [Render without opening Blockbench](#render-without-opening-blockbench)
- [Model checks and versioning](#model-checks-and-versioning)
- [Connect Blockbench](#connect-blockbench)
- [Codex](#codex)
- [Find and download plugins](#find-and-download-plugins)
- [Open models automatically](#open-models-automatically)
- [Code Mode in Python](#code-mode-in-python)
- [Minecraft Java model variants](#minecraft-java-model-variants)
- [Working with textures](#working-with-textures)
- [Rotate a tesseract and record a clip](#rotate-a-tesseract-and-record-a-clip)
- [Triangular shield](#triangular-shield)
- [Add glow to a model](#add-glow-to-a-model)
- [Synchronize and check animations](#synchronize-and-check-animations)
- [Check a model and record with a moving camera](#check-a-model-and-record-with-a-moving-camera)
- [Create GIFs and MP4s from game captures](#create-gifs-and-mp4s-from-game-captures)
- [Tool reference](#tool-reference)
- [File handling and limits](#file-handling-and-limits)
- [Tests](#tests)

</details>

## Quick start

**Version 0.21.1 · Linux · Rust 1.90+**

From the repository root, build the server and install the executable in the local `bin` directory. If you unpacked a prebuilt Linux x86_64 release, skip to the UV check.

```sh
cargo build --release --locked
install -Dm755 target/release/blockbench_mcp bin/blockbench_mcp
```

Check the included model’s UV layout. This check runs without Blockbench, Minecraft or Python.

```sh
./bin/blockbench_mcp --workspace workspace call uv_check '{"source":"copper_orbit/native/model.geo.json","texture":"copper_orbit/native/texture.png","limit":8}'
```

Expect 198 faces, 300 checked edges and `stretched=0`. All tool input and output paths are relative to `workspace`. Git tracks only the demo files and `.gitkeep` in that directory.

## Render without opening Blockbench

The server can render a still, record a video and trace an image coordinate back to a texture pixel. The [Python example](../scripts/examples/offline.py) walks through this process with Copper Orbit. It takes a project snapshot, adds a highlight to a copy of the atlas and checks which other faces will change. To generate an MP4 as well, install FFmpeg and append `--movie`.

```sh
python3 scripts/examples/offline.py offline_orbit
```

| Original frame | Atlas pixel | Copy with highlight |
| :---: | :---: | :---: |
| ![Copper frame](media/offline_before.png) | ![Selected pixel outlined in yellow](media/offline_pixel.png) | ![New highlights on the rivets](media/offline_after.png) |

In the original frame, `[222, 155]` hits the south face of `rivet_7` at atlas pixel `[27, 1]`. Eight rivets share the same texture on all six sides, so changing one pixel affects 48 faces.

### Preview an unpainted model

Since 0.15.0, `clay` accepts a six-digit RGB color for unpainted surfaces. Use it to compare shapes. Soft contact shadows make raised details easier to see from the front. This example creates two cubes and renders them without a PNG or UV layout.

```sh
./bin/blockbench_mcp --workspace workspace call model_save '{"model":{"elements":[{"from":[0,0,4],"to":[16,16,12]},{"from":[4,4,12],"to":[12,12,15]}]},"out":"bare_frame.json","auto_open":false}'
./bin/blockbench_mcp --workspace workspace call render_offline '{"source":"bare_frame.json","clay":"c9cbd6","size":512,"samples":2,"span":20,"yaw":14,"pitch":12,"out":"bare_frame.png","preview":false}'
```

Cubes without `faces` show all six sides. For explicit Java or BBModel faces, the color applies to sides without an assigned map. Faces hidden with `texture: null` stay hidden. You can keep an embedded atlas on the core and use `clay` on surrounding parts. Assigned textures still require an image. GeckoLib cubes without UVs also support solid colors.

Color and contact shading affect only the render, leaving geometry, maps and UVs intact. Shadows use visible depth, so thin or occluded parts may cast no shadow. Set `shade: false` to disable shading. Clay works with stills, sequences, videos and repeated picks via `uv_pick`. A solid surface hit returns `kind="clay"`, coordinates and a part name, without `texel`, `uv` or a magnified texture swatch.

### Identify a face

Run this Python example from the repository root. The CLI accepts the same parameters with `call render_offline` and `call uv_pick`.

```python
from scripts.blockbench import Blockbench

with Blockbench("workspace") as bb:
    bb.call("status")
    frame = bb.call("render_offline", source="copper_orbit/project/model.bbmodel",
                    animation="orbit", time=0.5, size=384, samples=3,
                    yaw=32, pitch=27, distance=62, span=24, out="orbit.png", preview=False)
    pick = bb.call("uv_pick", **frame["view"], x=222, y=155, preview=True)
    if pick["hit"]:
        print(pick["hit"]["cube_path"], pick["hit"]["face"], pick["hit"]["texel"])
```

- Coordinates start at zero in the top-left corner of the original PNG. Reuse the returned `view` to preserve the camera, time, bone selection and materials.
- `hit` includes the bone, cube, index, side, scene coordinates, color and face path. Background hits return `null`. The `uv` field uses UV units and `texel` uses integer PNG coordinates. For stretched textures, compare these with `corners` and the density estimate from `texture_audit`.
- `layers` runs from the camera to the nearest opaque surface, allowing picks behind glass. Set `limit` to 1–64 layers (default 8). Use `preview=true` for a magnified atlas region. With antialiasing, `sample=[sx,sy]` selects an individual sample within the pixel.

### Models, camera and lighting

- For GeckoLib, specify `source` and `texture`. To animate, add the `animations` path and `animation` clip name. A BBModel with one embedded PNG needs only the project file and embedded clip name. An external `texture` overrides the embedded map for one call. Static Minecraft Java models can inherit from a file under `assets`.
- Use `render_offline` for cubes with one atlas. BBModel rendering respects visibility, the group hierarchy, box UVs and per-face UVs. Numeric Euler angles, translations and scales support linear and stepped interpolation. Complex expressions, quaternions and other interpolation modes require the editor. Use `mesh_render` for meshes.
- Pass `bones=["outer"]` to render only cubes belonging directly to the selected bones. Parent transforms still apply. The model on disk stays unchanged.
- Specify `yaw` and `pitch` in degrees and `center` and `span` in Blockbench units. Set `distance` to enable perspective. By default, the camera fits the first pose. For close-ups, set the center and span manually.
- `size` sets the side length to 64–1536 pixels. With `samples=2`, the renderer takes four samples per pixel without blurring the atlas pattern. Use 1–4 samples per axis with `size × samples ≤ 4608`. The background is opaque and defaults to `100e1b`.
- For emission, supply matching `texture="base.png"` and `emission="emission.png"` dimensions. Adding emission to a `texture.png` with baked glow doubles the light. Use `ambient` (0–1) for base brightness and `gain` (0–2) for emission strength. Each sample accounts for glass depth and opaque occlusion. Colors may differ from the editor or game.

### Meshes, cubes and animation in a Free project

Since 0.18.0, `mesh_render` reads meshes and per-face UV cubes from a single `.bbmodel`. One embedded atlas is enough. You can also provide separate base and emission PNGs of equal size. Use `lighting="faceted"` for flat polygon shading.

```python
with Blockbench(workspace="workspace", auto_open=False) as bb:
    bb.call("status")
    view = dict(source="machine.bbmodel", animation="spin", center=[0, 40, 0],
                span=100, size=640, texture="base.png", emission="emission.png",
                translucent=True, additive=True, lighting="faceted", preview=False)
    bb.call("mesh_render", **view, time=0.5, out="still.png")
    bb.call("mesh_render", **view, times=[i/25 for i in range(25)], fps=25,
            format="mp4", out="turn")
```

This example requires two maps and a project with a `spin` clip at least one second long. Omit `animation` for the rest pose. A named clip starts at time zero by default. Local group keys support linear or stepped interpolation. `times` preserves order and duplicates. Each timestamp can have a corresponding `camera_path` entry. Combine `time` with `camera_path` to orbit a frozen pose. For a sequence, `out` must name a new directory.

Set `translucent=true` to blend glass layers in depth order. Add `additive=true` to show emission on transparent surfaces. Opaque frames block light behind them. To crop an image, set `crop=[x,y,width,height]` on a `texture` layer in source PNG pixels.

`mesh_check` examines geometry in the rest pose. Missing faces can leave open edges on individual effect planes. `mesh_export` saves static OBJ, MTL and texture files. Keep the original BBModel for editable animation.

### Static block for NeoForge 1.21.1

```sh
./bin/blockbench_mcp --workspace workspace call mesh_export '{"source":"machine.bbmodel","neoforge_block":"my_mod:machine","out":"pack"}'
```

`pack/assets/my_mod` contains OBJ, MTL, a PNG texture, block and item models and one blockstate variant. Export divides vertex coordinates by 16, so 0–16 along each axis spans one Minecraft block. The origin stays fixed. Use a single combined atlas and a new directory for each export. Copy the contents of `pack` into `src/main/resources` and register the block and item in your mod under the same identifier.

### Record a full clip and resume interrupted captures

```sh
./bin/blockbench_mcp --workspace workspace call render_offline '{"source":"copper_orbit/project/model.bbmodel","animation":"orbit","size":384,"samples":2,"yaw":32,"pitch":27,"format":"mp4","fps":25,"out":"orbit_movie","preview":false}'
```

One call saves `animation.mp4`, `preview.png` and `capture.json` in a new directory. Choose `format="gif"` for GIF or `both` for both formats. With `format="frames"`, the server returns ordered `frames` paths for `encode_animation`. Saving PNGs requires no FFmpeg installation.

Set `start` and `duration` in seconds or list `times` in the desired order. By default, the server captures one clip without repeating the final pose. Static models can use a camera path without animation. Supply one `camera_path` object per frame with the desired `yaw`, `pitch`, `span`, `center` and `distance` fields. Set `workers` to 1–8 threads. `margin` reports the smallest border, `edge_frames` lists frames near the image edge and `blank_frames` flags frames filled with the background color.

For long captures, use a new `checkpoint` directory separate from `out`. After an interruption, repeat the call with `resume=True`. Set `max_new` to stop after a specific number of new frames. This example records 100 frames in batches of up to 40.

```python
from scripts.blockbench import Blockbench

job = dict(source="copper_orbit/project/model.bbmodel", animation="orbit",
           size=384, yaw=32, pitch=27, samples=2, fps=25, format="mp4",
           out="finished", checkpoint="turn_frames", max_new=40, preview=False)
with Blockbench("workspace") as bb:
    bb.call("status")
    result = bb.call("render_offline", **job)
    while not result["capture"]["complete"]:
        result = bb.call("render_offline", **job, resume=True)
    print(result["files"])
```

The checkpoint holds settings, PNGs and checksums. The server verifies the settings, version, model, maps and animation. If they differ, start a new capture in a fresh directory. You can change the thread count, output format, destination and batch size. Final files appear only when `capture.complete=true`. Verified frames remain available for reuse. Allow disk space for the PNGs and a temporary copy during encoding.

MP4 and PNG jobs support up to 1,920 frames and 1.44 billion pixels. GIF and dual-format jobs support 960 frames and 320 million pixels. The total limit including antialiasing is six billion samples. Use an even size for MP4. Frame rates range from 1 to 50 fps.

## Model checks and versioning

Python examples assume `from scripts.blockbench import Blockbench`. Substitute your own model paths relative to the workspace.

### Audit lighting and texture changes

`texture_audit` works offline with a single GeckoLib geometry, Java model or cube-based BBModel with one atlas. Supply `source`. Only projects with one embedded PNG can omit `texture`. An external texture takes precedence. When passing `emission`, set `texture` to the base before adding glow. Supply `reference` to compare against a previous version. All PNGs must have identical dimensions.

```bash
./bin/blockbench_mcp --workspace workspace call texture_audit '{"source":"native/model.geo.json","texture":"native/base.png","emission":"native/emission.png","reference":"before/base.png","gain":1.05,"limit":8}'
./bin/blockbench_mcp --workspace workspace call texture_audit '{"source":"mount.bbmodel","reference":"before/texture.png"}'
```

- `changes.bones` and `changes.examples` identify bones and faces using changed pixels. `shared_pixels` counts pixels with multiple references. Under changes, `unused_pixels` counts edits outside valid UVs. Bounds `[x0,y0,x1,y1]` exclude the right and bottom edges.
- BBModel checks cover visible cubes and enabled faces. In examples, `cube_path` identifies the original element. `uv_source` points to the face UVs for explicit layouts or the cube’s `uv_offset` for box UVs.
- `alpha.faces` distinguishes opaque areas, cutouts, translucent surfaces, emission-only surfaces and empty faces. `emission.clipped_pixels` counts pixels where any channel exceeds 255 when combining base and emission over black with alpha applied. `clipped_white_pixels` counts those that turn white. `gain` controls emission strength from 0 to 2 (default 1). The estimate excludes scene shading and occlusion.
- `density` sets the target pixels per model unit and defaults to the median across faces. `density.examples` lists edges exceeding the relative `tolerance` of 0–1 (default 0.1). Mixed densities may be intentional.

`limit` caps each list at 1–100 entries (default 20). Examples prioritize distinct atlas regions. Invalid faces appear in `invalid_examples` and do not count toward coverage. Limits are 8,192 cubes, 2048 × 2048 PNGs and 32 million pixels across distinct UV rectangles.

### Compare two model versions

`model_diff` runs offline. Both files must use the same format (GeckoLib, Java or BBModel). Java comparisons resolve local parent files. GeckoLib and Java support paired external PNGs. GeckoLib also supports tracks from separate files.

```python
with Blockbench("workspace") as bb:
    bb.call("status")
    report = bb.call("model_diff",
        source="old/model.geo.json", target="new/model.geo.json",
        animations="old/model.animation.json", target_animations="new/model.animation.json",
        texture="old/texture.png", target_texture="new/texture.png", mask=True, limit=12)
    print(report["equal"], report["counts"], report["texture"])
```

`counts` reports additions, removals and changes to bones, cubes, surfaces, UVs, metadata, animations and textures. `changes` includes original indices on both sides. `limit` allows 0–256 examples (default 32). Numeric comparisons use absolute tolerance `epsilon=0.000001`. Set it to 0 for exact comparisons. For reordered unnamed or identically named parts, exact matches take priority. If several identical parts change, the server matches by shape and name. It compares stored channel keys without playback.

For two `.bbmodel` files, use `bb.call("model_diff", source="old.bbmodel", target="new.bbmodel", mask=True)`. The comparison includes hidden cubes, root elements and groups. `source_cube` and `target_cube` index the respective `elements` arrays. UUIDs link records only within each file. Selection, group expansion and local editor paths are ignored. Faces with `texture=null` are disabled. Box UV comparisons use stored parameters.

BBModel requires cubes, one embedded single-layer PNG and unambiguous group and clip names. Group animators support `position`, `rotation` and `scale` keys. Animation controllers and mixed formats are unsupported. The server ignores external project references. Do not supply separate PNGs or animation JSON files for this pair.

With `mask=True`, the Python client returns a PNG in `png_base64`. Pink pixels mark exact RGBA differences. All other pixels are transparent. `texture.bounds` excludes the right and bottom edges. No files are created.

### Model snapshots

`model_snapshot` saves an exact copy of a GeckoLib, Java or BBModel source and selected assets without opening Blockbench.

```python
with Blockbench("workspace") as bb:
    bb.call("status")
    bb.call("model_snapshot", mode="create", source="engine/model.geo.json",
            texture="engine/texture.png", emission="engine/emission.png",
            animations="engine/model.animation.json", project="engine/working.bbmodel",
            out="snapshots/engine_01")
    report = bb.call("model_snapshot", mode="verify", source="snapshots/engine_01")
    print(report["entries"], report["total_bytes"])
    bb.call("model_snapshot", mode="restore", source="snapshots/engine_01", out="recovered/engine")
```

Snapshots and restored copies require new directories. `manifest.json` records roles, standard names, sizes and SHA-256 checksums. Verification checks directory contents, file types and data. Extra files, subdirectories and symlinks are prohibited. Limits are 32 MiB per asset, 96 MiB total and 16 KiB for the manifest.

Only supplied files are copied. External references in Java JSON and BBModel remain intact without fetching linked files. Before sharing, remember that the original BBModel may contain local paths. Checksums detect corruption but cannot establish authorship.

### Animation constraints and loop closure

`motion_check` measures distances between points, movement between successive poses and the difference between the start and end of a selected interval. This example checks the inner frame radius in Copper Orbit.

```sh
./bin/blockbench_mcp --workspace workspace call motion_check '{"source":"copper_orbit/native/model.geo.json","animations":"copper_orbit/native/model.animation.json","animation":"orbit","samples":33,"points":[{"bone":"inner"},{"bone":"inner","cube":0}],"pairs":[{"a":0,"b":1,"distance":5.629165}],"max_step":1,"loop_tolerance":0.001}'
```

`{"bone":"inner"}` selects the bone pivot. Add `cube` to select a cube center by its zero-based index within the bone. Specify `offset` along local cube axes as fractions of edge length from −0.5 to 0.5. For example, `[0,0,0.5]` selects the center of the positive Z face. Use `{"position":[0,8,0]}` for a fixed reference.

In `pairs`, supply point indices `a` and `b`, expected `distance` and `tolerance`. The default checks for coincidence within 0.001. Set `max_step` and `loop_tolerance` to flag jumps and loop mismatches. `pairs[].worst_time` reports the time of greatest deviation. `points[].step_start` and `step_end` mark the largest step.

By default, the check samples 33 poses from zero through the end of the clip. Use `samples` for 2–960 equally spaced poses or provide strictly increasing `times` in seconds. Add samples around brief impacts. Loop closure compares the first and last selected poses. For BBModel, specify the embedded animation name and omit the `animations` file.

### Intersections, z-fighting and gaps

`collision_check` inspects GeckoLib, Java and BBModel cubes without opening the editor. Try it on the included model.

```sh
./bin/blockbench_mcp --workspace workspace call collision_check '{"source":"copper_orbit/native/model.geo.json","gap":0.05,"limit":8}'
```

`intersections` counts pairs of solid parts penetrating beyond `tolerance` (default 0.00001). `z_fighting` counts overlapping visible faces pointing in the same direction and separated by at most `coplanar` (0.001). Contact between opposing faces is safe. `gaps` counts positive distances up to `gap` (0.05). Set `gap=0` to skip gaps. Distances use world units. Visibility follows face definitions without sampling atlas alpha. Intentional overlaps also appear in the report.

For GeckoLib, pass the `animations` path and `animation` name. BBModel needs only the embedded clip name. Specify `time` or 1–960 `times` in seconds. Counts accumulate across poses. To narrow the check, list the direct owners of the cubes in `bones`. Set `limit` to 1–100 examples. Split checks into smaller batches if they exceed 10 seconds, two million cube transforms or two million candidate pairs.

### Collision shapes

`collision_shape` fills a 3D grid from a model and returns it without writing a file. This example shows a hollow housing with a separate connecting rod.

```python
import base64

shape = bb.call("collision_shape", origin=[0, 0, 0], size=[16, 16, 16], density=2,
                capsules=[{"from": [8, 8, 8], "radius": 7.5, "inner": 6.5},
                          {"from": [8, 1, 8], "to": [8, 15, 8], "radius": 0.5}])
bits = base64.b64decode(shape["bits"])
width, height, depth = shape["size"]
index = (10 * height + 16) * width + 16
occupied = bool(bits[index // 8] & (1 << (index % 8)))
```

Supply a Java, GeckoLib or BBModel cube model in `source`. Filter by direct cube owners with `bones`. For flat glass, use `sheet_thickness=1`. The grid tests cell centers, so surfaces with no thickness can disappear. For a closed Free BBModel mesh, set `mesh=True`. Holes and cavities larger than the grid spacing survive. Select `animation` and `time` for animated models and add the `animations` path for GeckoLib.

Input `origin` and `size` use model units. Density ranges from 1 to 4 cells per unit, with a maximum of 2,097,152 cells per request. Output `size` gives dimensions in cells and `filled` counts occupied cells. Bits run from least to most significant, with X varying fastest, followed by Y and Z. For chains, add `capsules` with endpoints `from` and `to` and a `radius`. Omit `to` for a sphere. Set `inner` for a hollow interior of that radius.

## Connect Blockbench

1. Drag [plugin/blockbench_mcp.js](../plugin/blockbench_mcp.js) into Blockbench Desktop or select **File → Plugins → Load Plugin from File**. Keep the file name and location unchanged. Blockbench uses this path on subsequent launches.
2. Allow access to the `bb_mcp` directory in the Blockbench profile and the `net` module. The connection uses a local Unix socket. Enable GeckoLib Animation Utils to open Copper Orbit in its original format.
3. Check the connection and create your own copy of the demo with Python 3.10+.

```sh
./bin/blockbench_mcp --workspace workspace call status '{}'
python3 scripts/examples/copper_orbit.py my_orbit
```

A successful connection returns `connected=true`. The script opens a new tab and saves two frames, a BBModel, geometry, animation and texture in `workspace/my_orbit`. Choose an unused name for subsequent runs. To disconnect, select **Tools → Blockbench MCP · Connect / Disconnect**.

Tested with Blockbench Desktop 5.1.3 on Linux, including Flatpak. The plugin declares 5.1.0 as its minimum version. The transport does not support Windows or the web editor. Without the GeckoLib plugin, new geometry defaults to Bedrock. Opening a `.bbmodel` requires support for its declared format.

## Codex

Check for an existing registration with `codex mcp get blockbench --json`. If none exists, add the server once from the repository root.

```sh
codex mcp add blockbench -- "$PWD/bin/blockbench_mcp" --workspace "$PWD/workspace"
```

The server bundles [pixel_art_converter_v4.py](../scripts/pixel_art_converter_v4.py). To switch from an older external converter, remove `--converter` and its path from the registration. Update absolute paths in the client settings if you move the directory. Start a new Codex session after changing the registration. The client launches the server over stdio without a separate background service.

After loading the plugin, try this prompt in Codex.

> Use blockbench to open copper_orbit/project/model.bbmodel in a new tab. Check the UVs. Show the original pose and the orbit clip at 0.5 seconds from the same angle. Leave the model unchanged.

If several windows are open, call `status` and select an `instance` number. For scripts, replace 12345 in `python3 scripts/examples/copper_orbit.py another_orbit --instance 12345` with your window number. For the CLI, select a window directly with `--socket /path/to/number.sock`.

## Find and download plugins

Searching the [official Blockbench catalog](https://github.com/JannisX11/blockbench-plugins) requires `curl` with HTTPS support. The editor can stay closed. Installed plugins are listed locally.

```sh
./bin/blockbench_mcp --workspace workspace call plugin_list '{"scope":"installed"}'
./bin/blockbench_mcp --workspace workspace call plugin_list '{"query":"animation","blockbench_version":"5.1.3","compatible_only":true,"limit":8}'
./bin/blockbench_mcp --workspace workspace call plugin_info '{"id":"geckolib"}'
./bin/blockbench_mcp --workspace workspace call plugin_download '{"id":"geckolib","out":"plugins/geckolib"}'
```

Search by title, ID, author, description or tags. Each word must appear in at least one field. Results default to 20 rows. Set `limit` to 1–100. Pass `next_offset` as the next page’s `offset` until it returns `null`.

MCP plugin 0.7.0 lists plugins from the selected window with versions and `enabled` states. If you loaded an older local file, press **F** in Blockbench and select **Reload Plugins**. With multiple windows, pass `instance` from `status`. Without a connection or with an older plugin, the server may return a partial file list from profile directories. In that case, `source` is `profile` and unknown states are `null`.

Compatibility depends on the Desktop client type and declared version range. Supply `blockbench_version` or use a connected window. Insufficient information yields `compatible=null`. Check the dependencies listed in the plugin details separately.

`available` indicates whether the repository contains the JS file. If `false`, the entry remains visible but downloading reports a missing file. If GitHub returns an incomplete file list, `available` is `null`. You can still try the standard download path.

The process caches the catalog in memory for ten minutes. Set `refresh=true` to update it. Search terms are processed locally. The catalog and files come from the same commit in the official repository. Pass `version` and `catalog_revision` from the entry to download the exact version you reviewed.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    info = bb.call("plugin_info", id="geckolib")
    result = bb.call("plugin_download", id=info["id"], version=info["version"],
                     catalog_revision=info["catalog_revision"], out="downloads/geckolib")
    print(result["files"], result["plugin"]["sha256"])
```

By default, `plugin_download` creates `plugins/<id>` in the workspace. It contains `<id>.js` and `metadata.json` with the version, source URL, size and SHA-256 checksum. Existing directories stay intact. Choose another `out` for a second copy.

Downloading never installs or runs plugins, even with `--auto-open`. Use SHA-256 to compare copies. Review the source and requested permissions before installation. In **Plugins**, choose **Load Plugin from File** and select the downloaded JS. Keep its name and location. The [Blockbench plugin guide](https://blockbench.net/wiki/docs/plugin/) describes filename requirements.

## Open models automatically

Add `--auto-open` before `call` or `serve`, or include it in your MCP client’s launch arguments. It defaults to off. Check `status.auto_open` for the current setting.

```sh
./bin/blockbench_mcp --workspace workspace --auto-open call uv_pack '{"source":"copper_orbit/native/model.geo.json","texture":"copper_orbit/native/texture.png","animations":"copper_orbit/native/model.animation.json","density":2,"out":"orbit_preview","preview":false}'
```

The flag applies to `model_save`, `mesh_build`, `project_copy` and `uv_pack`. Per-call `auto_open` takes precedence. For example, pass `false` for intermediate results. Both `model_read` and `export` require explicit `auto_open=true`. UV checks, standalone PNGs and animation JSON files do not open tabs.

```python
from scripts.blockbench import Blockbench

with Blockbench(auto_open=True) as bb:
    result = bb.call("model_read", source="copper_orbit/native/model.geo.json", auto_open=True)
    print(result["auto_open"])
    if bb.project:
        print(bb.live("scene", detail="summary"))
```

Plugin 0.6.0 remembers the source path on import. Repeated requests select the existing tab and preserve unsaved changes. Use `project_open` to reimport from disk in a new tab. For multiple windows, pass `instance` from `status`.

The server loads geometry, `texture.png` and `model.animation.json` from the output directory. Emissive models use `base.png` and `emission.png`. For `name.geo.json`, it looks for adjacent `name.png`, `name_light.png` and `name.animation.json` files. Override paths on read or save with `texture`, `emission` and `animations`. BBModel uses embedded assets.

| `auto_open.status` | Result |
| --- | --- |
| `opened` or `reused` | The plugin confirmed that it opened or selected a tab. The `editor` field contains a summary that the Python client retains for `bb.live`. |
| `launched` | With no active connection, the server passed the path to `blockbench` or Flatpak. This confirms launch only. Automatically attaching separate PNGs and clips requires a connected plugin. |
| `skipped` | A standalone animation file requires geometry. |
| `failed` | See `auto_open.error` for the cause. Output files have already been saved. Retry with `model_read` and `auto_open=true` on the saved model. |

With an explicit `--socket` or `instance`, the server never launches another window. On `failed` or `launched`, Python clears its previous project binding to prevent accidental edits to another model.

## Code Mode in Python

[Code Mode](https://blog.cloudflare.com/code-mode/) lets you express a sequence of actions as a program. The [Python client](../scripts/blockbench.py) starts one Rust server per `with` block. The local script processes intermediate data, builds operations and sends them over MCP. The plugin does not execute arbitrary code from requests. The client requires only the Python 3.10+ standard library.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    state = bb.open_project(name="sample", format="geckolib", width=16, height=16)
    with bb.batch("Posts") as add:
        add({"op": "group", "name": "frame"})
        for i, x in enumerate((-4, 3)):
            add({
                "op": "cube", "parent": "frame", "name": f"bar_{i}",
                "from": [x, 0, 0], "to": [x + 1, 8, 1],
                "faces": {"all": [0, 0, 1, 8], "up": [2, 0, 3, 1], "down": [2, 0, 3, 1]}
            })
    bb.paint([{"op": "line", "x": 0, "y": 2, "x2": 0, "y2": 5, "color": "625a74"}])
    print(bb.live("uv_check"))
    bb.render("sample/preview.png", size=384)
    bb.export("sample/project", "bbmodel")
```

See [scripts/examples/copper_orbit.py](../scripts/examples/copper_orbit.py) for the full orbit example with rotated UVs and palette painting. A `bb.batch` block groups element edits into one Undo step. If the block raises an exception, the client discards the pending batch. A separate `paint` call creates its own Undo step.

`bb.attach()` binds to the active tab. `bb.live(...)` tracks its UUID and revision. On conflicts, inspect `bb.live("scene", detail="full")` or reselect the active tab with `attach`. Review changes before retrying. Use `bb.call(...)` for local files and requests with explicit parameters.

Client environment variables include `BB_BIN` for the executable, `BB_WORKSPACE` for the working directory, `BB_SOCKET` for the window socket and `BB_CONVERTER` for an external converter. By default, the client searches `target/release`, `bin` and `target/debug` in that order. Python defaults to the project’s `workspace` directory. The CLI uses the current directory unless you specify `--workspace`.

## Minecraft Java model variants

Save the geometry in `assets/example/models/block/frame.json`, select it as the variant’s parent and override the texture. If the original faces reference `#0`, simply replace the `0` entry in `textures`.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    child = "assets/example/models/block/blue_frame.json"
    bb.call("model_save", out=child, auto_open=False,
            model={"parent": "example:block/frame", "textures": {"0": "example:block/blue"}})
    resolved = bb.call("model_read", source=child, resolve_parent=True)
    print(len(resolved["model"]["elements"]))
```

By default, `model_read` returns the file contents. With `resolve_parent=true`, the server follows the parent chain to the first `elements` array. It merges texture slots and `display` camera positions by key, giving child values priority. Source files remain unchanged.

When given a `source` path, `uv_check`, `uv_pack` and `project_open` resolve geometry automatically. Pass the PNG in `texture` for color checks or editor use. Keep the chain within the workspace’s `assets/<namespace>/models` tree. Unqualified parents default to `minecraft`. The server reads up to 16 parent files locally without fetching models from the game JAR or the network.

## Working with textures

### Compare resolutions and edit pixels

Since 0.5.0, `pixel_convert` runs a [converter](../scripts/pixel_art_converter_v4.py) embedded in the binary. It requires Python 3 and Pillow with `Image.Resampling` available in isolated mode. Optional NumPy speeds up metric calculations. Run the first command to check dependencies. For the second, place an aligned PNG at `workspace/aligned.png`.

```sh
python3 -I -c 'from PIL.Image import Resampling'
./bin/blockbench_mcp --workspace workspace call pixel_convert '{"source":"aligned.png","out":"variants","sizes":[80,48,27],"filter":"nearest","colors":48,"preview":false}'
```

The converter writes PNGs and `report.json` to `workspace/variants`. Supply one to six sizes for the longer side. The aspect ratio stays fixed. Use `preserve_alpha=true` for partial transparency. To compare nearest and adaptive filtering, run the other filter in a new directory. Inspect thin details, corners and color transitions on the model. The report measures differences from the original image. Artistic choices are up to you.

In `status`, `converter_source` is `bundled` for the embedded script or `external` for an explicit override. To test a trusted alternative, pass `--converter /absolute/path/to/script.py` before `call` or `serve`. The Python client accepts `BB_CONVERTER`. After editing `scripts/pixel_art_converter_v4.py`, rebuild the server and update the executable in `bin`. Run `python3 scripts/pixel_art_converter_v4.py --help` for direct use and automatic size selection.

```sh
./bin/blockbench_mcp --workspace workspace call texture '{"source":"variants/texture_27x27.png","out":"corrected.png","operations":[{"op":"pixel","x":4,"y":3,"color":"756c84"},{"op":"stamp","x":5,"y":3,"rows":["aba","c.c"],"palette":{"a":"3c344e","b":"857a95","c":"2c2639"}}],"preview":false}'
```

Use `RRGGBB` or `RRGGBBAA` with an optional `#` prefix. Coordinates start at zero in the top-left corner. A dot in a stamp skips the cell unless the palette assigns it a color. The server applies `fill`, `replace`, `rect`, `line`, `pixel` and `stamp` in order. When resizing an existing atlas, scale individual regions according to their UVs. Shrinking the entire PNG can shift thin strip boundaries.

### Paint in face coordinates

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    bb.open_project(source="copper_orbit/project/model.bbmodel")
    face = {"cube": "stone", "side": "north"}
    preview = bb.live("texture", face=face)
    print(preview["width"], preview["height"], preview["face"]["shared"])
    if preview["face"]["shared"] == 0:
        bb.paint([{"op": "pixel", "x": 3, "y": 3, "color": "fcffbd"}], face=face)
```

When several faces share an atlas region, `shared` counts the other overlapping faces. All six crystal faces in this example share a pattern. Pass `allow_shared=True` to edit them together. To separate regions, run `uv_pack` and open the resulting copy. The preview shows only the selected face with rotation and mirroring applied. `out` saves the full PNG. For linked or layered textures, work on a flattened embedded copy.

### Inspect seams without opening the editor

`uv_preview` renders the cubes of one GeckoLib bone to PNG. To compare two atlases, keep the camera settings identical and choose separate output files. This command produced the [outer bone preview](media/uv_preview.png).

```sh
./bin/blockbench_mcp --workspace workspace call uv_preview '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","size":384,"yaw":32,"pitch":27,"out":"frame_preview.png","preview":false}'
```

The orthographic camera faces south by default. Use `yaw=90` for the east face or `pitch=90` for the top. Set `center=[x,y,z]` in local Blockbench coordinates and `span` in model units or use automatic framing. Set `size` to 64–1536 pixels per side. `background` accepts hexadecimal RGB or RGBA.

The preview includes only the selected bone’s own cubes with their rotations and `inflate` values. It ignores bone rotations, child groups and clips. Each face has constant shading. Pixels with alpha below 128 are discarded and the rest appear opaque. For glow, use the combined preview map. This tool runs without the plugin and never starts the editor.

### Check and repack UVs offline

```sh
./bin/blockbench_mcp --workspace workspace call uv_check '{"source":"copper_orbit/native/model.geo.json","texture":"copper_orbit/native/texture.png","limit":8}'
./bin/blockbench_mcp --workspace workspace call uv_pack '{"source":"copper_orbit/native/model.geo.json","texture":"copper_orbit/native/texture.png","animations":"copper_orbit/native/model.animation.json","density":2,"padding":1,"out":"packed_orbit","preview":false}'
```

- `stretched` counts faces with different pixel densities along the two axes. `worst_ratio` equals 1 for equal densities. Relative `tolerance` defaults to 0.02.
- `out_of_bounds` and `degenerate` count faces outside the atlas and faces with zero area. `issues` includes JSON Pointer paths to individual faces.
- With a PNG, `checked_edges` and `different_edges` compare adjacent faces of **the same cube**. A copper and steel seam may differ intentionally. The check excludes contacts between cubes and `.png.mcmeta` frame boundaries.
- `density` sets pixels per model unit. For a part 0.3125 units thick and a desired width of three pixels, use 3 / 0.3125 = 9.6. Pass `9.6` in JSON. Fractional UV dimensions are preserved. Each region gets separate space and `padding`, which can increase the game PNG dimensions.
- `match_edges` defaults to off. Set it to `true` to match colors along shared edges of a cube using colors already present at the seam. `edge_pixels_changed` counts replacements before padding. This can erase material boundaries or change transparency. Use it on uniform surfaces and inspect the copy.
- Repacking creates a new directory. Editor projects transfer clips automatically. For JSON input, supply the `animations` path. Without a source PNG, the server generates a checkerboard to check proportions. Open the new geometry with `texture.png` and, if present, `model.animation.json`.

## Rotate a tesseract and record a clip

The gallery effects require Python 3.10+ and a separate Cargo example. After building the server, run this command from the repository root.

```sh
cargo build --release --locked --example effects
```

The scripts accept JSON as an argument or on stdin. Select a directory with `--workspace`. Set `"auto_open":true` to open the result through `model_read`. Python scripts also honor `Blockbench(auto_open=True)`. Since 0.21.0, the generators run as standalone examples outside the MCP catalog.

`tesseract.py` projects a four-dimensional cube from a single cubic frame with the editor closed. For recording and pose measurements, load plugin 0.2.0 or later.

```sh
python3 scripts/effects/tesseract.py '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","period":7.68,"steps":96,"depth":3,"out":"hyper_orbit"}'
```

The new `workspace/hyper_orbit` directory will contain `model.geo.json`, `model.animation.json` and `texture.png`. Pass `model` instead of `source` to use an in-memory JSON object. Select a `bone` with eight cube corners, twelve edges and an optional center piece. Use cubes with per-face UVs, no rotation and no inflation. Parent bone rotations do not transfer. Check the source UV report and inspect how the crossbars fit at several angles.

Set `period` to 0.25–120 seconds per revolution. A symmetrical frame repeats its silhouette four times per turn. `depth` (2.25–8) controls perspective along the fourth dimension. Choose `steps` from 32 to 384 in multiples of four. More steps improve linear interpolation accuracy and increase the game JSON file size.

Use `breaks` and optionally `phase_degrees` to simulate a damaged frame. In this example, one edge is broken and another has a flickering bridge. At step 20, the mechanism briefly reverses and catches up with the cycle.

```python
from scripts.blockbench import Blockbench
from scripts.effects.tesseract import tesseract

phases = [step * 3.75 for step in range(97)]
phases[20] = phases[19] - 1
with Blockbench() as bb:
    tesseract(bb, source="copper_orbit/native/model.geo.json", bone="outer",
            texture="copper_orbit/native/texture.png", steps=96, phase_degrees=phases,
            breaks=[dict(edge=1, start=0.25, end=0.75, cap=[25, 1, 4]),
                    dict(edge=22, start=0.25, end=0.75, cap=[25, 1, 4], bridge=[25, 1, 1])],
            out="broken_orbit")
```

- Edge numbers must be unique. Slice edges use `4 × slice + side` (0–15), with sides ordered Z−, Z+, Y−, Y+ in GeckoLib coordinates. Connectors use `16 + 4 × corner + link` (16–31), matching `hyper_rod_corner_link`.
- `start` and `end` are fractions of the length measured from the start of the local axis, with `0 < start < end < 1`. Leave room for two contacts. Shortening an edge also crops its UVs.
- `cap` and the optional `bridge` select a square atlas tile as `[u, v, side]`. The bridge gets a child bone `hyper_contact_N` and pulses across the edge. For emissive material, use the corresponding emission map region.
- `phase_degrees` requires exactly `steps + 1` equally spaced time samples. Start at 0°, end at 360° and keep each absolute change within 15°. Rotation and projection use the same samples.

For the next example, start Blockbench with the plugin enabled. MP4 requires a local FFmpeg installation with libx264. Open the files from the previous step in a new tab and record a full revolution.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    bb.open_project(name="hyper_orbit", source="hyper_orbit/model.geo.json",
                    animations="hyper_orbit/model.animation.json", texture="hyper_orbit/texture.png")
    bb.export("hyper_orbit/editable", "bbmodel")
    info = bb.render_animation(
        "tesseract_rotate", "hyper_orbit/rotation", fps=25, size=384, format="both",
        center=[0, 8, 0], span=32, distance=38, yaw=45, pitch=-35.26439, background="17151e"
    )
    print(info["capture"])
    bb.live("playback", animation="tesseract_rotate", mode="seek", time=0.96)
    cubes = [e for e in bb.live("scene", pose=True)["elements"] if "world" in e]
    print(cubes[0]["world"])
```

- Set `start` and `duration` in seconds. Capture includes the start and excludes the end. The server rounds the frame count to the nearest integer. For GIFs, choose a rate with a whole number of hundredths of a second per frame, such as 25 or 50 fps. Limits are 1–50 fps, an even side length of 64–1024 pixels, 480 frames and 110 million pixels per call.
- The `gif`, `mp4` and `both` formats save the video, first frame `preview.png` and settings `capture.json`. Specify the background with six hexadecimal digits. `margin` reports the smallest border in pixels. If zero, check whether the entire model fits and increase `span` if needed.
- Set `center` in Blockbench scene coordinates. `span` sets the frame width at the target plane. Set `distance` for perspective or omit it for an orthographic camera. Automatic framing locks the center and width to the first frame.
- Pass `overlays=["second_clip_name"]` to `playback` or `render_animation` for up to eight additional clips by name or UUID. The main clip determines capture length. Consider using different bones for body motion and rotation. With different periods, the final combined pose may differ from the initial pose.
- With `pose=true`, `scene` returns each cube’s world center and three edge vectors. Adding half a vector to the center gives the corresponding face center. Page through large projects using `offset` and `limit`.
- Keep the original tab active and avoid manually changing clips during capture. The plugin restores the timeline afterward. If the connection drops, capture ends after 30 seconds without requests. Switching tabs does not force the previous project back into focus.

## Triangular shield

After [building the example](#rotate-a-tesseract-and-record-a-clip), run the [shield script](../scripts/effects/geodesic_shell.py) to create a GeckoLib geodesic sphere with translucent triangular panels. You can leave the editor closed.

```sh
python3 scripts/effects/geodesic_shell.py '{"radius":23.75,"detail":1,"strut":0.36,"center":[0,76,0],"glass":0.052,"color":"9478dc","accent":"acdeff","out":"shield"}'
```

- `center` sets XYZ in GeckoLib coordinates. The radius ranges from 0.1 to 2048 model units. `strut` sets the edge thickness to 0.001–0.15 times the radius (default 0.018).
- `detail=0` generates 20 triangles and `detail=1` generates 80. Adjacent panels share an edge. `glass` (0–1) sets opacity at the panel center. Zero leaves only struts and joints.
- `color` sets the glass and glowing strut color. `accent` highlights the joints. Use RRGGBB colors.
- Since 0.17.0, the frame can have a separate matte finish. For example, `"color":"a0a0a0","frame_color":"000000"` produces gray glass with opaque black struts and joints. The frame emits no light. Set the impact color independently with `contact_color`. Omit `frame_color` to retain glowing struts and joints.
- The new directory contains `model.geo.json`, a combined preview `texture.png` and separate `base.png` and `emission.png` maps. UV checks appear in `report` and `emission_report`.

### Rotation and beam contact

```sh
python3 scripts/effects/geodesic_shell.py '{"radius":23.75,"detail":1,"strut":0.36,"center":[0,76,0],"glass":0.052,"color":"9478dc","accent":"acdeff","spin_period":15.36,"spin_tilt":27,"contact_angle":36,"contact_color":"8231ed","out":"rotating_shield"}'
```

Set `spin_period` to 0.1–600 seconds to generate `model.animation.json`. The `shield_spin` animation rotates the struts, glass and joints once per period. The axis defaults to vertical. Set `spin_tilt` to 0–60 degrees for a figure-eight path. Over 15.36 seconds, the example tilts up to 27° forward and backward and 18° sideways. The `shield` bone tilts the axis and `shield_rotor` spins the shell around it.

For a contact patch, specify an angular radius of 5°–60° with `contact_angle`. `contact_color` defaults to `color`. The `shield_contact` bone sits on the +Z axis and stays fixed as the sphere spins. The original model shows it fully expanded. For several beams, copy the bone under each emitter group and rotate the groups around the sphere center. To expand the arc, scale X and Y from 0.001 to 1. Use the square of that value for Z, with a minimum of 0.001.

Rotation and contact are independent. Rotation preserves the original maps. Adding a contact patch expands the atlas from 128 × 64 to 128 × 384 while keeping existing element coordinates.

During single-atlas capture, plugin 0.10.0 writes depth only for opaque areas before adding light. The glowing core remains visible through glass. For large models in perspective, clipping planes adapt to scene size.

## Add glow to a model

After [generating the tesseract](#rotate-a-tesseract-and-record-a-clip) in `hyper_orbit`, run this command from the project root. The editor can stay closed.

```sh
python3 scripts/effects/glow.py '{"source":"hyper_orbit/model.geo.json","texture":"hyper_orbit/texture.png","animations":"hyper_orbit/model.animation.json","bone":"outer","animation":"tesseract_rotate","radius":6,"sparks":6,"edges":true,"color":"148aff","accent":"56ffe7","gain":0.93,"out":"luminous"}'
```

The `workspace/luminous` directory will contain geometry, clips and three PNGs. The original texture remains in the top-left corner of the atlas. `report` and `emission_report` check UVs and seams separately for the base and emission maps.

| File | Usage |
| --- | --- |
| `base.png` | Render standard geometry with alpha cutout. |
| `emission.png` | Render the same pose again with additive RGB blending, depth testing enabled and depth writes disabled. The game renderer must support this pass. |
| `texture.png` | Open alongside geometry and clips for a standard preview or BBModel export. The combined texture approximates color and transparency. |

For accurate layer compositing in MCP captures, load plugin 0.3.0 or later. The `emission` map belongs to the open tab and applies only during capture. Keep both maps alongside the model for future sessions.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    bb.open_project(name="luminous", source="luminous/model.geo.json",
                    texture="luminous/base.png", emission="luminous/emission.png",
                    animations="luminous/model.animation.json")
    bb.render_animation("tesseract_rotate", "luminous/movie", fps=20, size=256,
                        format="gif", center=[0, 8, 0], span=36, distance=72,
                        yaw=27, pitch=14, ambient=0.8, background="100e1a")
```

- `bone` selects the anchor and `radius` sets the effect size in model units. With `edges=true`, eligible rods and joints in the anchor subtree receive strips and halos. New bone names start with `glow_`.
- Set `sparks` to 0–16. Zero disables both outer sparks and inner dots. `pad_y` adds a ring at a fixed height. Use `rest` to name a separate existing idle clip.
- Each source PNG pixel must correspond to one UV unit. Effects require 96 extra pixels on the right within the maximum width of 2048. Supply a `mask` PNG matching the source dimensions to override automatic highlights. Each pixel contributes RGB multiplied by alpha.
- During generation, `gain` (0.05–2) sets map brightness. During capture, `ambient` (0–1) controls base lighting and `gain` (0–2) controls the contribution of the generated map. Both capture multipliers default to 1. The default background for emissive captures is `100f18`.

### Share an atlas across multiple parts

On a new `texture` canvas, place 1–64 PNGs in `layers`. Each entry needs `source`, `x` and `y`. The entire PNG must fit. Each successive layer replaces pixels including alpha, then the server applies `operations`. The total input limit is 16,777,216 pixels. When assembling the model, shift each part’s UV coordinates by its atlas offset.

```sh
./bin/blockbench_mcp --workspace workspace call texture '{"width":64,"height":32,"layers":[{"source":"copper_orbit/native/texture.png","x":0,"y":0},{"source":"copper_orbit/native/texture.png","x":32,"y":0}],"out":"pair.png","preview":false}'
```

## Synchronize and check animations

`animation_sync` merges two motions of different lengths into one GeckoLib clip. Try the included `copper_orbit` example with a shield that rotates once every eight seconds. The motions must use different bones or different channels of the same bone.

```sh
python3 scripts/effects/geodesic_shell.py '{"radius":12,"spin_period":8,"spin_tilt":27,"out":"orbit_shell"}'
./bin/blockbench_mcp --workspace workspace call animation_sync '{"source":"copper_orbit/native/model.animation.json","animation":"orbit","overlay":"orbit_shell/model.animation.json","clip":"shield_spin","out":"combined.animation.json"}'
./bin/blockbench_mcp --workspace workspace call animation_check '{"source":"combined.animation.json","animation":"orbit","limit":8}'
```

The resulting `orbit` clip lasts eight seconds. The `inner` bone turns twice and the shield once. For playback, the model must contain the bones from both clips. The command leaves geometry separate. The longer period must be a multiple of the shorter one. The server repeats the shorter track and continues counting turns without duplicate keys at the join. Use looping clips with numeric position, rotation or scale keys, including both endpoints of each channel.

`animation_check` also works on a standalone clip. The report gives the result in `ok`, the total number of problems in `issue_count` and examples by bone and channel in `issues`. It checks timing, range and matching poses at the loop boundary, accounting for complete turns. `limit` (1–100) affects example counts only. The checker does not evaluate MoLang expressions.

## Check a model and record with a moving camera

This example uses `orbit_shell` from the previous section. Enable the Blockbench plugin and install FFmpeg. First, `model_check` verifies bone relationships, clip targets, map dimensions and UVs without opening a tab. Then `pose_probe` measures the shield radius in five poses, including the loop boundary. The video contains 200 frames over eight seconds.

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

In `pose_probe`, `target` accepts a name or UUID. Use `offset=[0, 0, 0]` for the cube center or `[0, 0.5, 0]` for the center of its top face. Each local axis accepts −0.5 to 0.5 times the edge length. For groups, use the pivot. Plugin 0.12.0 measures only the requested elements. Cube measurements via paginated `scene` responses were tested with 0.9.0. That mode requires at least one visible cube. For a stationary group pivot on an older plugin, use its known fixed position.

Each pair contains zero-based indices, an expected distance and a tolerance. Omit `distance` to check for coincidence. Pair reports include `min`, `max`, `max_error`, `worst_time` and `ok`. Set `samples=False` for summaries only. Limits are 256 points, 512 pairs and 960 timestamps. The number of points multiplied by the number of timestamps must not exceed 65,536.

`render_frames` saves up to 1,920 PNGs per call at 64–1536 pixels per side and up to 1.44 billion pixels total. Omit `camera_path` for a fixed camera. Otherwise, supply one object per entry in `times`. The `yaw`, `pitch`, `center`, `span` and `distance` fields override global settings for that frame only. Both tools restore the mode and timeline position. Blockbench 5.1.3 limits the timeline to 0–1000 seconds, so requests outside that interval fail.

In plugin 0.12.0, `bb.live("scene", detail="summary")` reports `mode` and, in Animate mode, the `timeline` state. This includes the main and active clip UUIDs, current time, playback state, selected track UUID and selected key count. After capture, the plugin restores track and key selections even if it switched animations during the check.

### Resume a capture

After the first frame, the server writes `capture.json` and checksums. If the connection drops, keep the same tab active and the revision unchanged, then retry with `resume=True`. A new process can read the original settings from the capture directory.

```python
import json
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    manifest = json.loads((bb.workspace / "orbit_frames/capture.json").read_text())
    request = dict(manifest["request"], resume=True)
    capture = bb.call("render_frames", **request)
    print(capture["captured"], capture["reused"])
```

The server verifies the project, settings, camera path and checksums before capturing missing frames. Choose a new directory if you reopened the original project or changed the sequence files. After an encoding failure, pass the existing `frames` list to `encode_animation` again with a new `out`.

### Prepare copies for the editor

```sh
./bin/blockbench_mcp --workspace workspace call animation_reduce '{"source":"orbit_shell/model.animation.json","animation":"shield_spin","rotation":0.05,"preserve":["shield_rotor"],"out":"preview.animation.json"}'
./bin/blockbench_mcp --workspace workspace call project_copy '{"source":"copper_orbit/project/model.bbmodel","out":"half_orbit.bbmodel","name":"half_orbit","scale":0.5,"visible_box":[2,2,0.25]}'
```

`animation_reduce` removes intermediate keys from a copy of the selected GeckoLib clip. Specify at least one local axis error threshold. Use model units for `position`, degrees for `rotation` and a scale factor for `scale`. `preserve` keeps all keys on the listed bones. Nonlinear channels, expressions, other clips and channels without a tolerance stay intact. The server preserves rotation reversals and avoids merging keys into a new step of 180° or more. Check important joints with `pose_probe` because parent rotation can amplify small local deviations.

`project_copy` saves a new cube-based BBModel. `scale` (0.001–128) applies to dimensions, pivots, translations and their control points. UVs, angles and duration stay unchanged. Scaling requires per-face UVs and numeric translations. Use `texture` to replace one embedded atlas with a single-layer PNG of identical dimensions. Set `auto_open=true` to open the copy.

## Create GIFs and MP4s from game captures

Use `encode_animation` for rectangular game frames. You need FFmpeg and equally sized PNGs in the workspace. Blockbench can stay closed. For example, 192 frames named `frames/000.png` through `frames/191.png` produce 7.68 seconds of footage at 25 fps.

```python
from scripts.blockbench import Blockbench

with Blockbench() as bb:
    frames = [f"frames/{i:03}.png" for i in range(192)]
    result = bb.call("encode_animation", frames=frames, fps=25, format="both",
                     out="movie", preview=False)
    print(result["capture"])
```

Files follow list order. Pass `width=640` to downscale proportionally or omit it for the original resolution. MP4 requires even dimensions on both axes. Transparent areas use the RRGGBB `background` color. Choose 1–50 fps. GIFs loop indefinitely. For a smooth loop, avoid duplicating the first frame at the end.

| `encode_animation` format | Frames per call | Total pixels before downscaling |
| --- | ---: | ---: |
| `mp4` | 1–1920 | 1.44 billion |
| `gif` or `both` | 1–960 | 320 million |

For MP4s exceeding 480 frames or 320 million source pixels, the server caps bitrate based on duration and verifies that the output fits within 32 MiB. See `capture.mp4_maxrate_kbps` for the calculated cap. The [capture limits for `render_animation`](#rotate-a-tesseract-and-record-a-clip) are separate.

## Tool reference

| Tool | Description |
| --- | --- |
| `status` | List windows, versions, workspace, automatic opening settings and converter availability. |
| `plugin_list` | Search the catalog or list installed plugins. |
| `plugin_info` | Look up plugin details, dependencies and compatibility by ID. |
| `plugin_download` | Save JavaScript and metadata in a separate directory without installing the plugin. |
| `mesh_build` | Build an editable Free project from vertices, faces and a PNG. |
| `mesh_check` | Check mesh geometry in the rest pose. |
| `mesh_render` | Render BBModel meshes and cubes to stills and videos. |
| `mesh_export` | Export a static model as OBJ and MTL with textures and optional NeoForge assets. |
| `model_check` | Check GeckoLib geometry, bone relationships, clip targets and maps before opening. |
| `model_diff` | Compare two files of the same format for changes to bones, cubes, UVs, keys and PNGs. |
| `model_snapshot` | Create and verify a snapshot of a model and its assets or restore it to a new directory. |
| `collision_check` | Check for intersections, small gaps and potential z-fighting between faces pointing in the same direction. |
| `collision_shape` | Convert cubes, closed meshes and capsules to a collision bit grid. |
| `motion_check` | Measure distances, jumps and loop closure across selected poses. |
| `model_read` | Read Java JSON, geometry, animations and BBModel files. Use `resolve_parent=true` to load inherited Java geometry. |
| `model_save` | Save JSON to a new file. Java models can use `parent` instead of an `elements` array. |
| `pixel_convert` | Generate PNG variants and a report using the bundled converter or a launch-time override. |
| `project_copy` | Scale a project including translation keys and replace the embedded atlas. |
| `project_open` | Create a tab or open a model copy with a texture and clips. |
| `scene` | List elements, UUIDs and the revision. Use `detail=full` for UVs and `pose=true` for the current pose. |
| `edit` | Add or modify cubes, groups, rotations, parent relationships, clips and UVs. |
| `texture` | Read or paint a PNG, a live atlas or a face region. |
| `texture_audit` | Check density, transparency, clipping and usage of changed pixels. |
| `uv_pick` | Identify a visible face and atlas pixel from coordinates in a `render_offline` image. |
| `uv_check` | Check stretching, out-of-bounds UVs, zero area and mismatched edges. |
| `uv_preview` | Preview seams and texture orientation on one bone’s cubes without opening the editor. |
| `uv_pack` | Generate a separate UV layout and PNG with uniform pixel density. |
| `pose_probe` | Measure world positions and distances at selected clip times. |
| `render` | Capture a clean frame without the grid or editor overlays. Supports perspective. |
| `render_offline` | Render models and record animations offline with camera controls, transparency and glow. |
| `render_frames` | Capture PNGs with a fixed or moving camera and resume interrupted sequences. |
| `render_animation` | Record clips as GIF or MP4 with consistent camera settings. |
| `animation_check` | Check GeckoLib keys and compare the first and last poses. |
| `animation_reduce` | Remove redundant linear keys from a clip copy within a specified error threshold. |
| `animation_sync` | Combine two motions into one looping clip when one period is a multiple of the other. |
| `encode_animation` | Encode existing PNGs as GIF or MP4 while preserving the aspect ratio. |
| `playback` | Control a clip with `seek`, `play`, `pause` and `stop`. Times are in seconds. |
| `history` | Apply `undo` or `redo` if the revision matches. |
| `export` | Write a new directory in `native` or `bbmodel` format. |

Run `./bin/blockbench_mcp tools` to inspect schemas. The CLI accepts JSON as an argument or on stdin after `call NAME`. MCP returns images as separate content blocks. Python and the CLI return them in `png_base64`. Target the active editor tab with `project` and pass the `revision` from the last successful read. Undo affects the latest step in that tab’s shared history.

## File handling and limits

- The server writes only to relative paths within the selected workspace. Normal saves and exports refuse to overwrite files or directories. When working on a mod, place copies in `workspace`. Java exports retain game asset references. Map the bundled `texture.png` to those references when copying assets into the mod.
- Game exports and UV checks use cube geometry and one atlas. Free projects are saved as BBModel. `edit` uses Blockbench coordinates. Imported BBModel textures must be embedded PNGs. External asset paths, history and reference images do not transfer to the project copy.
- Each input file or message can be up to 32 MiB. Static PNGs can be up to 2048 × 2048. A batch supports up to 2,048 geometry operations or 8,192 paint operations. Renders are square, 64–1536 pixels per side.
- Local processes running as the current user can access the plugin. Disconnect it from the Tools menu when necessary. Use trusted projects and scripts. Python runs with the permissions of the user who starts it.
- If `connected=false`, check plugin loading, permissions and the connection menu. Automatic discovery checks `~/.var/app/net.blockbench.Blockbench/config/Blockbench/bb_mcp` and `$XDG_CONFIG_HOME/Blockbench/bb_mcp`, falling back to `~/.config`. Use `--socket` for a custom profile. If `converter=false`, check or remove the explicit script path. `converter` reports script availability. Python and Pillow are checked at conversion time.

## Tests

After building, run the offline tests. `Cargo.lock` pins dependencies. With a local Cargo cache, you can add `--offline`.

```sh
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked --example effects
BB_BIN="$PWD/bin/blockbench_mcp" python3 -B -m unittest discover -s tests -p 'test_*.py'
```

With Pillow installed, the tests use the bundled converter by default. Set `BB_CONVERTER="$PWD/scripts/pixel_art_converter_v4.py"` to test an external version. Run `BB_SOCKET=/absolute/path/to/window.sock python3 -B tests/live.py` against a dedicated Blockbench test instance with Blockbench MCP and GeckoLib Animation Utils enabled. The script opens several tabs and tests batch edits, undo, texture orientation, rendering, animations, projection paths, combined clips, reimport, distance checks, moving camera captures and resuming sequences. Video recording requires FFmpeg with libx264. Results were verified in the editor. In-game appearance also depends on your mod’s renderer.

For more information, see [Blockbench plugins](https://blockbench.net/wiki/docs/plugin/), [MCP initialization](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), [MCP versioning and compatibility](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) and [code execution with MCP](https://www.anthropic.com/research/code-execution-with-mcp).
