# Blockbench MCP

[Русская документация](../README.md) · [Blockbench plugin](../plugin/blockbench_mcp.js) · [Python example](../scripts/example.py)

Build and animate cube models, paint textures and inspect UVs from an MCP client, a Python script or the command line. The Rust server uses stdio for MCP and a local Unix socket for Blockbench Desktop. File tools work with the editor closed.

| Copper Orbit | 4D rotation | Emission and sparks |
| :---: | :---: | :---: |
| ![Animated turquoise frame and crystal](copper_orbit.gif) | ![A rotating tesseract with copper joints](tesseract.gif) | ![Glowing crystal and moving sparks](glow.gif) |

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

Expect 198 faces, 300 checked edges and zero stretched faces. For a second example, turn the outer frame into the tesseract shown above.

```sh
./bin/blockbench_mcp --workspace workspace call tesseract_rig '{"source":"copper_orbit/native/model.geo.json","bone":"outer","texture":"copper_orbit/native/texture.png","period":5,"steps":96,"depth":3,"out":"hyper_orbit"}'
```

The output directory `workspace/hyper_orbit` contains the geometry, animation and texture. All tool paths are relative to the selected workspace. Use a fresh output name each time. Run `./bin/blockbench_mcp tools` to see all 18 tools and their input schemas.

## Encode game captures

Version 0.4.0 adds offline encoding with FFmpeg. Pass an ordered list of same-sized PNGs in the workspace. The server keeps their aspect ratio. An optional `width` scales them down. Both output dimensions must be even for MP4. GIFs loop indefinitely.

```sh
./bin/blockbench_mcp --workspace workspace call encode_animation '{"frames":["frames/000.png","frames/001.png"],"fps":25,"format":"both","preview":false,"out":"movie"}'
```

## Add glow to the model

Run this after the previous example. It adds light planes to the moving bones, a pulsing core and orbiting sparks. The original UV coordinates stay in place.

```sh
./bin/blockbench_mcp --workspace workspace call glow_rig '{"source":"hyper_orbit/model.geo.json","texture":"hyper_orbit/texture.png","animations":"hyper_orbit/model.animation.json","bone":"outer","animation":"tesseract_rotate","radius":6,"sparks":6,"edges":true,"color":"148aff","accent":"56ffe7","gain":0.93,"out":"luminous"}'
```

Open `luminous/model.geo.json` and `luminous/model.animation.json` with `texture.png` for an approximate single-texture preview. For an additive in-game effect, draw `base.png` with alpha cutout, then draw the same pose with `emission.png`, additive RGB blending, depth testing and depth writes disabled. The game renderer must support that second pass.

For MCP snapshots and movies, use plugin 0.3.0 or later and pass `texture="luminous/base.png", emission="luminous/emission.png"` to `bb.open_project`. Set `ambient` between 0 and 1 and `gain` between 0 and 2 in `bb.render` or `bb.render_animation`. The extra map stays in memory for the current tab. Keep both PNG files for future sessions.

## Connect the editor

1. Load [blockbench_mcp.js](../plugin/blockbench_mcp.js) from its permanent location in Blockbench Desktop on Linux. The plugin needs access to its `bb_mcp` socket directory and the `net` module. Tested with Blockbench 5.1.3, including Flatpak.
2. Enable GeckoLib Animation Utils to open the [editable project](../workspace/copper_orbit/project/model.bbmodel) in its original format. You can also import the [geometry](../workspace/copper_orbit/native/model.geo.json) with the [texture](../workspace/copper_orbit/native/texture.png) and [animation](../workspace/copper_orbit/native/model.animation.json).
3. Confirm that `connected` is `true` and run the Python example with Python 3.10 or later. It opens a new tab and writes the result to `workspace/my_orbit`.

```sh
./bin/blockbench_mcp --workspace workspace call status '{}'
python3 scripts/example.py my_orbit
```

If several editor windows are open, pass `--instance` and the number from `status` to the example. Use the Blockbench Tools menu to disconnect the plugin. Local processes under your user account can interact with the editor while it is connected.

## Connect an MCP client

For Codex, run this once from the repository root, then start a new session.

```sh
codex mcp add blockbench -- "$PWD/bin/blockbench_mcp" --workspace "$PWD/workspace"
```

For other stdio clients, use the absolute path to `bin/blockbench_mcp` as the command. Pass `--workspace` and the absolute path to the existing `workspace` directory as two arguments.

Try asking the client to open `copper_orbit/project/model.bbmodel` in a new tab, check the UVs, then render the `orbit` clip at 0 and 0.5 seconds with the same camera.

## Optional dependencies

- `render_animation` uses FFmpeg for GIF and MP4 output. MP4 requires libx264.
- `pixel_convert` uses a separate, trusted `pixel_art_converter_v4.py` and Pillow. Provide the script's absolute path with `--converter` when launching the server. All other tools work without it.
- Run `cargo test --locked` and `BB_BIN="$PWD/bin/blockbench_mcp" python3 -B -m unittest discover -s tests -p 'test_*.py'` for offline tests. The [live tests](../tests/live.py) open several new tabs. Use a dedicated test window and set `BB_SOCKET` to its socket path.
