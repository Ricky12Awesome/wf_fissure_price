# WF Fissure Price

This project is based on
[wfinfo-ng](https://github.com/knoellle/wfinfo-ng)
since it has not been updated in over a year, 
decided to make a new project instead of a fork and 
just copy code when needed

I want this project to work more like
[WFinfo](https://github.com/WFCD/WFinfo)
(mainly just the overlay stuff)

## Project Status
Supports a Wayland desktop overlay and an in-game Vulkan overlay on Linux.
See the in-game HUD instructions below for Proton and native Vulkan games.

### Running the CLI

```sh
cargo run --package cli --bin wffp-cli
```

The CLI registers `io.github.Ricky12Awesome.WFFissurePrice` as its portal
application ID before requesting global shortcuts. When no matching
desktop entry is installed, it creates one in `$XDG_DATA_HOME/applications`
(normally `~/.local/share/applications`). This also supports running from Cargo;
the entry points to the current executable, updates if it moves, and is hidden
from application menus. Existing entries installed by a user or package are kept.
The `--shortcut-id` option identifies the shortcut action, independently of the
application ID.
Registration also works with `GTK_USE_PORTAL=1`.

### Pricing Data
- https://api.warframestat.us/wfinfo/prices (Platinum)
- https://api.warframestat.us/wfinfo/filtered_items (Ducats)


### Project Structure

* `./lib` is is the base and can be used in other projects
* `./bin` is shared code between binaries
* `./cli` is code for cli binary
* `./gui` is code for gui binary (not yet implement)
* `./overlay` is code for overlay stuff, this will probably be in its own crate for anyone to use

### In-game HUD (Linux Vulkan / Proton)

Build and install the CLI, shell launcher and opt-in Vulkan layer:

```sh
scripts/install-hud                         # defaults to ~/.local
scripts/install-hud --with-32               # also build a layer for 32-bit games
# Or: scripts/install-hud --prefix /absolute/install/prefix
```

Add the installation's `bin` directory to `PATH`. Steam launch options:

```text
wffp-hud %command%
```

For a native Vulkan executable:

```sh
wffp-hud /path/to/game arg1 arg2
```

`wffp-hud` is a shell script that calls `wffp-cli --overlay-method game -- ...`.
The CLI starts the game with the layer enabled for that process tree only, and
keeps OCR, pricing and font rendering in a separate worker. It preserves the
game command's exit status and removes its private session files on exit.
No game files or binaries are patched. The layer captures the game's presented
swapchain image **before** compositing the HUD into that same image. It creates
no window, Wayland surface, desktop screenshot request, or input grab. It works
with Proton games rendered through DXVK or VKD3D-Proton. Native OpenGL and
Windows-native Direct3D backends are not implemented.

Press **Home** to capture/recognize rewards; press it again to close the HUD.
The EE.log watcher also triggers capture/close when the default Steam Warframe
log exists. X11/Xwayland shortcuts are observed inside the game without grabbing
keys; modifiers such as `Ctrl+Home` work. For native Wayland surfaces, `auto`
switches to the global-shortcut portal, which may require the compositor's normal
shortcut authorization. `--game-shortcut portal` forces that path, and `none`
disables shortcuts. Gamescope's Xwayland display is queried inside the game, not
from the CLI's outer desktop environment.

Use the CLI directly to set options before the game command:

```sh
wffp-cli --overlay-method game --shortcut-trigger Ctrl+Home \
  --game-ui-scale 1.0 --overlay-theme legacy -- /path/to/game
```

All capture dimensions and HUD positions use physical swapchain pixels, avoiding
Wayland/X11 desktop scaling factors. `--game-ui-scale` adjusts the reward UI
coordinates relative to the default Warframe layout (for example, `0.8` for 80%).
`--overlay-scale` overrides the HUD's own scale. Anchors and margins work inside
the game frame; a resized swapchain rejects HUD images from the previous size
until the next capture. Ultrawide frames remain horizontally centered.

HDR10/PQ 10-bit swapchains are decoded from Rec.2020 to linear Rec.709 for OCR;
scRGB half-float swapchains retain their extended range while blending. The GPU
compositor blends in linear light, then encodes back into the original color
space and pixel format, preserving the game outside the HUD rectangle. Set
`WFFP_HDR_WHITE=203` to match the game's HDR UI/paper white in nits (80–1000;
default 203). OCR normalizes to that white and clips highlights. Supported formats
are RGBA/BGRA 8-bit UNORM/sRGB, both A2 RGB/BGR 10-bit packed formats, and RGBA16F;
supported spaces are sRGB nonlinear, HDR10 ST2084 and extended sRGB linear.
Protected, shared-present, unsupported-format or non-transferable swapchains are
left untouched and reported in the terminal.

Build dependencies: Rust, a C++17 compiler, CMake, Vulkan headers/loader,
`glslangValidator`, libX11 development files, and the existing Tesseract/Leptonica
and EGL dependencies. Install an English Tesseract model and DejaVu Sans, or set
`--game-font /path/to/font.ttf`. `--with-32` additionally needs the multilib C++
toolchain and 32-bit libX11/Vulkan libraries; the CLI remains 64-bit. Install under
a path visible inside Steam's runtime, such as `~/.local`; host `/usr` installations
may need Steam runtime/container packaging. Flatpak Steam needs its own accessible
layer and CLI installation. `--game-layer-dir` / `WFFP_LAYER_DIR` select a manifest
directory for development or custom packaging. `WFFP_CLI` overrides the shell
launcher's CLI executable.

### Headless verification

All tests run without windows, a compositor, or a display connection:

```sh
cargo test --workspace
tests/test-launcher.sh
cmake -S layer -B target/layer -DCMAKE_BUILD_TYPE=Release
cmake --build target/layer
env -u DISPLAY -u WAYLAND_DISPLAY ctest --test-dir target/layer --output-on-failure
cargo build --package cli --bin wffp-cli
tests/test-game-service.py                  # additionally requires Python Pillow
```

The Vulkan tests require the Khronos validation layer. The offscreen-image test
exercises the production GPU shader and capture path across all supported formats,
checks linear blending and unchanged pixels outside the HUD, and verifies capture
excludes the HUD. The WSI test uses `VK_EXT_headless_surface` to exercise the actual
loader, swapchains, queue hooks, resize and presentation. It skips explicitly when
the selected driver cannot present to a headless surface. To run entirely in
software, install Mesa Lavapipe and select its ICD with `VK_DRIVER_FILES` (older
loaders: `VK_ICD_FILENAMES`). No Xvfb or visible test application is needed.
The CLI integration test simulates the layer protocol, runs real Tesseract OCR,
and checks toggles, argument boundaries, exit status and cleanup. These checks do
not constitute a live Warframe/Proton, compositor shortcut or physical HDR-display
test.

Debug builds only write OCR diagnostic PNGs when `WFFP_OCR_DEBUG_DIR` is set
to an explicit output directory.

The normal visible-HUD path stays on the GPU and only copies the HUD rectangle.
OCR capture performs a synchronized readback on activation. The current layer
waits for its own GPU work before releasing transient resources; this can add
frame latency while visible. Queues without compute support use a CPU compositor.
