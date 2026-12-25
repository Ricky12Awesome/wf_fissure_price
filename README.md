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

### Settings

```sh
cargo run --package gui --bin wffp-gui
```

`scripts/install-hud` also installs it as **WFFP Settings** in the application menu.

The settings window edits `$XDG_CONFIG_HOME/wffp/config.toml` (normally
`~/.config/wffp/config.toml`), which `wffp-cli` and `wffp-hud` read when they start.
Changes are saved as you make them and apply the next time WFFP starts. Invalid
values are explained and not saved. The file can also be edited by hand: comments
and formatting are kept, and a file that can't be read is never overwritten.

The previews are drawn by the same code as the real reward cards. **Card colors**
only changes how the cards look, **Warframe theme** how rewards are recognized.
**Automatic** shows the newer of these:

- The theme set in Warframe, if you use WFHelper: it's in the same
  `$XDG_CONFIG_HOME/WFHelper/api-helper/inventory.json` that the owned counts are from.
  A theme you just changed shows up once WFHelper has updated that file.
- The theme that was detected when rewards last appeared, or by the
  [theme test](#in-game-hud-linux-vulkan--proton). WFFP keeps this in
  `$XDG_STATE_HOME/wffp/last-seen.toml`, along with whether Warframe ran on X11 or
  Wayland.

Conquera, Deadlock, Legacy and Lunar Renewal all have white text. WFFP tells them apart
by WFHelper's file. Without it, they are detected as Conquera, so choose yours instead.

Click **Change** and press the new shortcut to replace one. If your desktop already
uses it, or it's on the number pad, write it in the file instead. This only applies in
X11 mode. In Wayland mode, WFFP uses the desktop's global shortcuts: Hyprland ignores
the keys that WFFP asks for, and other desktops may as well. **Automatic** uses the mode
that fits what Warframe runs on, so the window shows the shortcuts for both. On Hyprland,
those for Wayland are the names to bind in its config:

```lua
hl.bind("Home", hl.dsp.global("io.github.Ricky12Awesome.WFFissurePrice:wf_fissure_price_activate"))
```

```ini
# hyprland.conf
bind = , Home, global, io.github.Ricky12Awesome.WFFissurePrice:wf_fissure_price_activate
```

Only the settings you want to change have to be in the file:

```toml
game_ui_scale = 0.8

[shortcut]
trigger = "Ctrl+Home"

[overlay]
anchor = "top-center"
margin = [620, 0, 0, 0] # top, right, bottom, left
theme = "dark-lotus"

[geometry]
method = "hyprland" # or [x, y, width, height], or a command that prints them

[misc]
detection_method = "auto" # or a theme, or "overlay" to use the one above
```

A few settings that are rarely needed are only in the file:

| Setting | Purpose |
| --- | --- |
| `overlay.scale_margin` | `false` keeps margins at the same number of pixels in every resolution |
| `overlay.method` | Backend of the desktop overlay |
| `shortcut.id` | Name of the capture shortcut for the desktop portal |
| `game_shortcut`, `shortcut.method` | Shortcut source of the in-game HUD and of desktop mode, if they have to differ |
| `game_layer_dir` | Folder with `VkLayer_wffp.json` |
| `misc.prices`, `misc.filtered_items` | Price data to use instead of downloading it |

Names and values match the command-line options, and `--verbose` prints every
setting in use in the same format. Options given on the command line override the
file. `--config FILE` uses another file, and `--config /dev/null` ignores yours.
Paths in it have to be absolute. An invalid config stops WFFP before the game starts.

### Pricing Data
- https://api.warframestat.us/wfinfo/prices (platinum)
- https://api.warframestat.us/wfinfo/filtered_items (ducats, vault status and
  the item list)

At launch, WFFP checks `prices.json` and `filtered_items.json` in
`$XDG_CACHE_HOME/wffp` (normally `~/.cache/wffp`). Each file is downloaded
if missing, corrupt or at least 48 hours old. The two are independent: if one
download fails, the other is still used and saved.

Rewards are shown with whatever data is available:
- If a download fails, usable cached data is kept, even when it is stale.
- Without platinum prices, cards show ducats and vault status. New parts that
  only the price list contains read `Unrecognized`.
- Without ducats and vault status, cards show platinum prices and mark the rest
  as unknown.
- With neither, the game still launches with the reward HUD disabled. The F8
  theme test keeps working. Desktop mode exits with an error.

WFFP sends one desktop notification per session via `notify-send` (libnotify)
saying what is missing or stale. In game mode, failed downloads are retried every
five minutes and the HUD picks up new data without a restart. Desktop mode
downloads only at startup, so restart it to try again.

New Prime parts can appear in prices before the equipment list catches up.
The HUD shows their platinum price and marks unknown ducat and vault data
with `?`. If a name can't be matched, its column reads `Unrecognized` and
other rewards stay in place. If no names match, the HUD stays hidden.


### Reward cards and WFHelper

The in-game and desktop overlays use the same themed cards. Equinox colors are
sampled from its in-game theme menu. Labels and values use the theme's primary
and secondary colors, with lightness adjusted for readability when needed.
Only the highest-priced reward gets a thicker outline and a subtle background
tint in the theme's accent color. Other cards keep their regular background
and thin silver outlines. In the part row, the same accent marks the offered
part, green marks parts with enough inventory, and silver marks missing parts.

Each card shows platinum, ducats, ducats per platinum
(D/P), vault status and the **SET** price from the same WFInfo snapshot. The
set price comes from the complete set listing. A dash means a value is
unavailable.

When WFHelper is installed, WFFP reads
`$XDG_CONFIG_HOME/WFHelper/api-helper/inventory.json` (normally
`~/.config/WFHelper/api-helper/inventory.json`) on each reward capture.
It reads the snapshot locally and never uploads or modifies it. Missing,
unreadable or unmapped data shows as unknown and pricing still works.

In **game mode**, leave the reward HUD open until the selection timer ends.
WFFP reads the selected corner marker and remembers the chosen part for later
rounds of the same mission, even with WFHelper’s relic overlay disabled. For
example, choosing a Braton Prime Stock updates the stock count on a later
Braton Prime Barrel card. A sync that already includes the stock will not count
it twice. Mission start, extraction, abort and log replacement reset these
in-memory counts. Desktop and offline captures use the WFHelper snapshot alone.

This is a visual estimate. A last-instant switch can be missed. WFFP skips a
pick if the reward or inventory count is unknown, the marker is ambiguous or
stale, or the screen is force-closed. It never assumes you picked your own
relic drop or the most valuable offer.

- **Crafted** means the finished item is currently owned. **In foundry** means
  its main blueprint is pending. **Not crafted** means neither is present.
  Sold gear and mastery history do not count as ownership.
- The fraction is owned / required for the offered part. Its icon is highlighted.
  A check marks a built component
  held separately from spare blueprints. Forma shows blueprints and built Forma.
- Parts and currency icons are bundled, so rendering requires no image requests.

The recipe mapping is generated with
`python scripts/update-sets.py /path/to/warframe-items/data/json` from
[WFCD warframe-items](https://github.com/WFCD/warframe-items/tree/fb450c77c528ad3d5530ab389a05fb0292f6f169/data/json).
Component art comes from [WarframeStat](https://cdn.warframestat.us/img/GenericGunPrimeBarrel.png).
Currency and Forma icons come from WFHelper. See `assets/WFCD-LICENSE` and
`assets/WFHelper-LICENSE` for attribution.

### Project Structure

* `./lib` is is the base and can be used in other projects, including the config
* `./bin` is shared code between binaries
* `./cli` is code for cli binary
* `./gui` is code for gui binary, the settings window
* `./overlay` is code for overlay stuff, this will probably be in its own crate for anyone to use

### In-game HUD (Linux Vulkan / Proton)

Build and install the CLI, shell launcher, settings window and opt-in Vulkan layer:

```sh
scripts/install-hud                         # defaults to ~/.local
scripts/install-hud --with-32               # also build a layer for 32-bit games
scripts/install-hud --without-gui           # leave out the settings window
# Or: scripts/install-hud --prefix /absolute/install/prefix
```

`CARGO_TARGET_DIR` is respected. A relative value is resolved from the repository
root.

Add the installation's `bin` directory to `PATH`. Steam launch options:

```text
wffp-hud %command%
# With HUD options:
wffp-hud --shortcut-trigger Ctrl+Home --overlay-theme legacy %command%
# With debug logging to a file:
wffp-hud --verbose --log /tmp/wffp.log -- %command%
# When rewards are not detected, with pictures of what was read:
wffp-hud --debug-dir /tmp/wffp-debug -- %command%
```

For a native Vulkan executable:

```sh
wffp-hud /path/to/game arg1 arg2
```

`wffp-hud` is a shell script that calls `wffp-cli --overlay-method game ...`.
The CLI starts the game with the layer enabled for that process tree only, and
keeps OCR, pricing and font rendering in a separate worker. It preserves the
game command's exit status and removes its private session files on exit.
Once the game has started, HUD failures such as a full `/tmp` are logged and never
end the game.
No game files or binaries are patched. The layer captures the game's presented
swapchain image **before** compositing the HUD into that same image. It creates
no window, Wayland surface, desktop screenshot request, or input grab. It works
with Proton games rendered through DXVK or VKD3D-Proton. Native OpenGL and
Windows-native Direct3D backends are not implemented.

Press **Home** to capture/recognize rewards; press it again to close the HUD.
On X11/Xwayland, the layer temporarily hides the cursor without moving it for
both reward and F8 theme captures. It lets already-rendered swapchain images pass
before reading a fresh frame, then restores visibility after readback (before OCR
finishes). Cancellation and capture errors also restore it. A 250 ms watchdog
restores it if rendering pauses; capture proceeds normally when hiding is
unavailable or times out. Native Wayland surfaces currently have no cursor-hiding
implementation. Desktop screenshot-portal capture is unchanged.
Rewards are also captured without the shortcut. Twice a second, the layer samples the
title in the upper-left corner from the game's own frame, and four times a second while
the reward screen is open. When the title is `VOID FISSURE/REWARDS`, WFFP reads the
rewards one second later, and again every half second while no name is readable. If only
some names are readable, it shows their prices and reads the rest again up to three
times. The HUD closes when the title is gone. If you close it yourself, it stays closed
for that screen.

EE.log is the second source, in case the title is unreadable. The EE.log watcher also
triggers capture/close. It finds the log through
`STEAM_COMPAT_DATA_PATH`, which Steam sets for launch commands in any library,
and otherwise looks in the default Steam library. Use `--ee-log FILE` to choose
the log yourself, for example in desktop mode with the game on another drive.
Automatic activation retains a deliberate 1.5-second delay for the
reward screen to appear; hotkey activation skips that delay.
The delay starts at `ProjectionRewardChoice.lua: Got rewards`, when reward data
is ready. Generic countdown expiration/closure and early UI-creation messages
do not trigger or dismiss the HUD. Reward selection completion, force-close, or
screen shutdown closes it. The game writes its log in blocks, so those entries can
be several seconds late; the HUD therefore also closes 15 seconds after the rewards
appeared, when the game's own countdown ends. Duplicate markers are ignored and
batched transitions are processed in log order. In game mode, selection close and manual shortcuts
cancel a pending delayed activation; the delay does not block log watching.
The watcher also handles logs/directories created after startup and periodically
checks appended lines if filesystem notifications are missed.
X11/Xwayland shortcuts are observed inside the game without grabbing
keys; modifiers such as `Ctrl+Home` work. For native Wayland surfaces, `auto`
switches to the global-shortcut portal, which may require the compositor's normal
shortcut authorization. `--game-shortcut portal` forces that path, and `none`
disables shortcuts. If the portal is unavailable, WFFP logs an error and the game
and automatic captures continue without the shortcut. Gamescope's Xwayland display
is queried inside the game, not from the CLI's outer desktop environment.

Press **F8** on **Options → Interface → Customize UI Theme → Theme** to toggle a
theme/OCR test overlay. It crops only the title after the `+`, samples repeated
letter strokes separately in the main title and accent-colored suffix, and runs
one OCR pass against `CUSTOMIZE UI THEME/THEME`. The avatar/reference patch and
background elsewhere on screen do not select the diagnostic theme. Theme names
are scored using both text colors; recognizing the same letters with different
filters is not evidence of a theme. Similar or HDR-clipped colors are reported
as **Ambiguous**, with candidate names, rather than choosing an arbitrary winner.
Press F8 again to close it;
Home continues to capture rewards. Set `--test-shortcut-trigger Ctrl+F8` to change
the test key. Both shortcuts use the selected X11/portal method and are disabled
by `--game-shortcut none`. The test overlay uses the same Vulkan capture and HUD
path as reward detection, so it requires an attached, supported swapchain.

Set HUD options before the game command. Everything from the executable onward
is passed to the game unchanged. An explicit `--` separator is optional:

```sh
wffp-hud --shortcut-trigger Ctrl+Home \
  --game-ui-scale 1.0 --overlay-theme legacy -- /path/to/game
```

`--verbose` (`-v`) enables debug logging, including configuration, theme detection
and OCR results. `RUST_LOG` can override the log level/filter. `--log FILE` appends
CLI diagnostics to a plain-text file instead of stderr; without `--log`, they go
to stderr. Vulkan-layer messages are also appended to that file and still go to
the game's stderr/Proton log. Game stdout and stderr are otherwise unchanged.
An invalid or unwritable log path stops the launcher before the game starts.
Debug logs include screenshot portal/decode time in desktop mode, GPU readback
and conversion/write time in game mode, and filtering, OCR, matching and HUD
processing times. Both reward and theme-test recognition reuse the initialized
Tesseract engine across activations; the first recognition includes model loading.

`--debug-dir DIR` collects what is needed to find out why the HUD did not appear, or
appeared at the wrong time. It implies `--verbose`, writes the log to `DIR/wffp.log`
unless `--log` is set, and in game mode saves up to 500 pictures per run:

- `*-capture-REQUEST-RESULT.png` is a frame the rewards were read from. `RESULT` is
  how many names were readable, for example `3of4`, or `unreadable`. To repeat the
  recognition, run `wffp-cli --now --image PICTURE --output cards.png --verbose`.
- `*-titles-closed.png` has the titles sampled during up to a minute, with the newest at
  the bottom, from when a reward screen closed.
- `*-titles-missed.png` has the same from when EE.log reported a reward screen whose
  title was not recognized.

The log names every picture when it is saved, along with why captures were started,
skipped, repeated and cancelled, and how late EE.log reported each event. The pictures
contain only the title and the row with the reward names, but the title is next to the
avatars of you and your squad.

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
Wine/Wayland pass-through swapchains are handled automatically: packed 10-bit
formats use HDR10/PQ, float16 uses scRGB, and 8-bit formats use sRGB. This infers
the pixel encoding from common DXGI formats; the native pass-through color space
and presentation settings are preserved. For a different encoding (for example,
10-bit SDR), set `--game-color-space srgb`, `hdr10`, or `scrgb`. Explicit Vulkan
color-space labels take precedence over this setting.
Theme detection compares the UI reference color's RGB proportions to tolerate
brightness changes, retains hue cues for saturated text, and OCR calibrates the
captured primary and header-accent colors. Themes with identical primary colors
are told apart by the theme in WFHelper's inventory, if there is one; otherwise use
`--detection-method` to select one explicitly.
`--overlay-theme` sets the colors of the cards, and rewards are recognized by it as
well unless `--detection-method` is `auto` or a theme.
Protected, shared-present, unsupported-format or non-transferable swapchains are
left untouched and reported in the terminal.

Build dependencies: Rust, a C++17 compiler, CMake, Vulkan headers/loader,
`glslangValidator`, libX11 and libxcb/xcb-xfixes development files, pkg-config,
and the existing Tesseract/Leptonica and EGL dependencies. The settings window
also needs the fontconfig and libxkbcommon-x11 development files. Install an English
Tesseract model and DejaVu Sans, or set
`--game-font /path/to/font.ttf`. `--with-32` additionally needs the multilib C++
toolchain and 32-bit libX11, libxcb/xcb-xfixes and Vulkan libraries; the CLI remains
64-bit. Install under a path visible inside Steam's runtime, such as `~/.local`;
host `/usr` installations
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

The settings window is built with [GPUI](https://github.com/zed-industries/gpui)
through [GPUI Kit](https://github.com/longbridge/gpui-kit). Its tests operate the real
window in memory. To look at it without a display, render every page in light and
dark to PNG files:

```sh
cargo run --package gui --example screenshot -- OUTPUT_DIR [CONFIG]
```

The `driver` feature lets a script or an agent operate the running app through
[GPUI Kit's driver](https://gpui-kit.com/docs/driver). It needs a display or a
virtual one, and can't take screenshots on Linux:

```sh
printf '%s\n' 'click label:"Position"' 'click label:"Bottom left"' |
  GPUI_KIT_DRIVER=stdin cargo run --package gui --features driver -- --config /tmp/wffp.toml
```

GitHub Actions runs these checks on pull requests and pushes to `main`, using Mesa
Lavapipe for the Vulkan tests. `.github/workflows/ci.yml` lists the required
Ubuntu packages. If several Clang versions are installed and `leptonica-sys` fails
with `unknown type name 'atomic_int'`, set `LIBCLANG_PATH` to the library directory
of your default `clang`, for example `/usr/lib/llvm-21/lib`.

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
OCR capture reads back only the reward-name strip, menu header and theme reference
sample. Theme-test capture includes only the title. During a tracked selection
the layer also reads a small square at each card’s upper-right corner every
150 ms for up to 20 seconds, without hiding the cursor or repeating OCR.
These regions retain their
original physical pixels and coordinates, including at fractional UI scales and
ultrawide resolutions. The compact `WFF2` frame message carries original frame
dimensions/request, a region count, and each region's x/y/width/height followed by
packed RGBA pixels. The CLI also accepts full-frame `WFF1` messages from older layers.
Rebuild/install both the CLI and layer with `scripts/install-hud` to enable region capture.
The game does not wait for this work: a capture is handed over by the first frame
presented after the GPU finishes it. HUD pixels are read and uploaded only when they
change, and GPU resources are reused per swapchain image until the HUD closes.
Queues without compute support use a CPU compositor, which does wait for the GPU.
