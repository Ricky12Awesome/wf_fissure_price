#!/usr/bin/env python3
"""Windowless CLI/OCR/layer-protocol integration using a simulated game process.

Usage: tests/test-game-service.py [path/to/wffp-cli] [layer-build-directory]
Requires Pillow, an English Tesseract model and DejaVu Sans. No display or portal.
"""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time


def wait_for(check, description):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.02)
    raise AssertionError("Timed out: " + description)


def region_frame(pixels, request, theme_only=False):
    # Physical coordinates at 1080p; production keeps a rounding margin too.
    regions = [(187, 45, 676, 45)]
    if not theme_only:
        regions.insert(0, (104, 85, 3, 3))
        regions.append((480, 412, 960, 48))
    message = bytearray(b"WFF2" + struct.pack("<IIQI", 1920, 1080, request, len(regions)))
    for x, y, w, h in regions:
        message.extend(struct.pack("<4I", x, y, w, h))
        for row in range(y, y + h):
            start = (row * 1920 + x) * 4
            message.extend(pixels[start:start + w * 4])
    return message


def game(fixture):
    assert sys.argv[3:] == ["two words", "-option", "literal*"], sys.argv
    session = Path(os.environ["WFFP_SESSION"])
    (fixture / "session-path").write_text(str(session))
    assert os.environ["WFFP_GAME_SHORTCUT"] == "none"
    assert os.environ["WFFP_TEST_HOTKEY"] == "Ctrl+F8"
    assert os.environ["WFFP_GAME_COLOR_SPACE"] == "auto"
    assert os.environ["WFFP_GAME_UI_SCALE"] == "1"
    assert os.environ["WFFP_TIMINGS"] == "1"
    assert "VK_LAYER_WFFP_hud" in os.environ["VK_INSTANCE_LAYERS"].split(":")
    assert Path(os.environ["WFFP_LOG_FILE"]) == fixture / "hud log.txt"
    print("game stdout is preserved", flush=True)
    print("game stderr is preserved", file=sys.stderr, flush=True)
    pid = os.getpid()
    (session / f"layer-{pid}").write_text(str(1920 * 1080))
    hud_path = session / f"hud-{pid}"
    toggle_path = session / f"toggle-{pid}"
    capture_path = session / "capture"
    for toggle_count in [1, 3]:
        toggle_path.write_text(str(toggle_count))
        request = int(wait_for(lambda: str(toggle_count) if capture_path.exists() and capture_path.read_text() == str(toggle_count) else "", "capture request"))
        assert request == toggle_count, (request, toggle_count)
        pixels = (fixture / "pixels.rgba").read_bytes()
        # Keep compatibility with older layers, then exercise sparse captures.
        frame = (b"WFF1" + struct.pack("<IIQ", 1920, 1080, request) + pixels
                 if toggle_count == 1 else region_frame(pixels, request))
        temp = session / "frame.tmp"
        temp.write_bytes(frame)
        temp.replace(session / f"frame-{pid}")
        wait_for(hud_path.exists, "OCR HUD response")
        hud = hud_path.read_bytes()
        assert hud[:4] == b"WFH1"
        x, y, w, h, fw, fh = struct.unpack("<6I", hud[4:28])
        assert (fw, fh, w, h) == (1920, 1080, 960, 120), (fw, fh, w, h)
        assert x + w <= fw and y + h <= fh
        assert len(hud) == 28 + w * h * 4
        assert any(hud[28 + c::4] != bytes(len(hud[28 + c::4])) for c in range(3))
        # A missing name gets only a header. The priced part after it must
        # retain its own column even though it is absent from filtered_items.
        def has_details(column):
            return any(hud[28 + (y * w + x) * 4]
                       for y in range(26, h)
                       for x in range(column * 240, (column + 1) * 240))
        assert [has_details(i) for i in range(4)] == [True, False, True, True]
        if toggle_count == 1:
            toggle_path.write_text("2")
            wait_for(lambda: not hud_path.exists() and capture_path.read_text() == "0", "toggle closes HUD")

    # Switch from a visible reward HUD to the independent theme diagnostic.
    test_toggle_path = session / f"test-toggle-{pid}"
    previous_request = int(capture_path.read_text())
    test_toggle_path.write_text("1")
    request = int(wait_for(lambda: capture_path.read_text() if int(capture_path.read_text()) > previous_request else "", "theme test capture"))
    assert (session / "test-capture").read_text() == str(request)
    pixels = (fixture / "theme-pixels.rgba").read_bytes()
    temp = session / "frame.tmp"
    temp.write_bytes(region_frame(pixels, request, theme_only=True))
    temp.replace(session / f"frame-{pid}")
    wait_for(lambda: hud_path.exists() and struct.unpack("<6I", hud_path.read_bytes()[4:28])[2:4] == (760, 170), "theme diagnostic HUD")
    test_toggle_path.write_text("2")
    wait_for(lambda: not hud_path.exists() and capture_path.read_text() == "0", "theme shortcut closes HUD")

    # Reward capture must still work after closing the theme test.
    toggle_path.write_text("4")
    request = int(wait_for(lambda: capture_path.read_text() if capture_path.read_text() != "0" else "", "reward capture after theme test"))
    assert not (session / "test-capture").exists()
    temp.write_bytes(region_frame((fixture / "pixels.rgba").read_bytes(), request))
    temp.replace(session / f"frame-{pid}")
    wait_for(lambda: hud_path.exists() and struct.unpack("<6I", hud_path.read_bytes()[4:28])[2:4] == (960, 120), "reward HUD after theme test")

    # Create EE.log's directory after watcher startup, as a launcher can do.
    ee_log = Path(os.environ["XDG_DATA_HOME"]) / "Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log"
    ee_log.parent.mkdir(parents=True)
    def append_log(*messages):
        with ee_log.open("a") as log:
            for message in messages:
                log.write("123.000 Script [Info]: " + message + "\n")

    def capture_request():
        value = capture_path.read_text() if capture_path.exists() else "0"
        return int(value) if value != "0" else 0

    def send_reward_frame(request):
        temp.write_bytes(region_frame((fixture / "pixels.rgba").read_bytes(), request))
        temp.replace(session / f"frame-{pid}")
        wait_for(hud_path.exists, "automatic reward HUD")

    append_log("ProjectionRewardChoice.lua: Relic reward screen shut down")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "log-driven close")
    append_log(
        "Created /Lotus/Interface/ProjectionRewardChoice.swf",
        "ProjectionsCountdown.lua: Countdown timer expired",
        "ProjectionsCountdown.lua: Relic timer closed",
        "ProjectionRewardChoice.lua: Pause countdown done",
    )
    time.sleep(0.25)
    assert not capture_request(), "UI creation is not reward readiness"
    started = time.monotonic()
    append_log("ProjectionsCountdown.lua: Relic timer closed", "ProjectionRewardChoice.lua: Got rewards")
    request = wait_for(capture_request, "automatic reward capture after data is ready")
    assert time.monotonic() - started >= 1.45, "automatic 1.5-second delay was shortened"
    send_reward_frame(request)
    append_log("ProjectionRewardChoice.lua: Got rewards", "ProjectionsCountdown.lua: Relic timer closed")
    time.sleep(0.25)
    assert hud_path.exists() and capture_request() == request, "duplicate/generic timers cleared the HUD"
    append_log("ProjectionRewardChoice.lua: Selection countdown done", "ProjectionRewardChoice.lua: Relic reward screen shut down")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "reward selection closes HUD")

    # Selection can close while the deliberate delay is still running.
    append_log("ProjectionRewardChoice.lua: Got rewards")
    time.sleep(0.2)
    append_log("ProjectionRewardChoice.lua: Reward choice force closed")
    time.sleep(1.7)
    assert not hud_path.exists() and not capture_request(), "stale delayed capture survived selection close"

    # A close for the old screen followed by a new ready marker in one write
    # must leave the new screen scheduled, regardless of notification batching.
    append_log("ProjectionRewardChoice.lua: Selection countdown done", "ProjectionRewardChoice.lua: Got rewards")
    request = wait_for(capture_request, "new cycle after batched close/open")
    send_reward_frame(request)
    append_log("ProjectionRewardChoice.lua: Selection countdown done")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "second automatic cycle closes")

    # Manual actions supersede a pending automatic request, including close.
    log_path = Path(os.environ["WFFP_LOG_FILE"])
    scheduled = log_path.read_text().count("Automatic reward capture scheduled")
    append_log("ProjectionRewardChoice.lua: Got rewards")
    wait_for(lambda: log_path.read_text().count("Automatic reward capture scheduled") > scheduled, "automatic scheduling before manual action")
    toggle_path.write_text("5")
    request = wait_for(capture_request, "manual capture during automatic delay")
    send_reward_frame(request)
    toggle_path.write_text("6")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "manual close during automatic delay")
    time.sleep(1.7)
    assert not hud_path.exists() and not capture_request(), "automatic delay overrode manual close"
    return 37


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--game":
        return game(Path(sys.argv[2]))
    from PIL import Image, ImageDraw, ImageFont
    root = Path(__file__).resolve().parent.parent
    cli = Path(sys.argv[1] if len(sys.argv) > 1 else root / "target/debug/wffp-cli").resolve()
    layer = Path(sys.argv[2] if len(sys.argv) > 2 else root / "target/layer").resolve()
    with tempfile.TemporaryDirectory(prefix="wffp-service-test-") as tmp:
        fixture = Path(tmp)
        prices = [{"name": "Braton Prime Barrel", "custom_avg": 12},
                  {"name": "Rauta Prime Stock", "custom_avg": 21.8}]
        filtered = {"errors": [], "relics": {k: {} for k in ["Lith", "Meso", "Neo", "Axi"]}, "ignored_items": {}, "eqmt": {"Test": {"type": "Primary", "vaulted": False, "parts": {"Braton Prime Barrel": {"ducats": 15}}}}}
        (fixture / "prices.json").write_text(json.dumps(prices))
        (fixture / "filtered.json").write_text(json.dumps(filtered))
        image = Image.new("RGBA", (1920, 1080), (0, 0, 0, 255))
        draw = ImageDraw.Draw(image)
        font_path = next(p for p in [Path("/usr/share/fonts/TTF/DejaVuSans.ttf"), Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")] if p.exists())
        font = ImageFont.truetype(str(font_path), 21)
        image.putpixel((105, 85), (255, 255, 255, 255))
        rewards = ["Braton Prime Barrel", "Mystery Reward", "Rauta Prime Stock", "Braton Prime Barrel"]
        for player, text in enumerate(rewards):
            x = 480 + player * 240 + (240 - draw.textlength(text, font=font)) / 2
            draw.text((x, 433), text, font=font, fill="white")
        (fixture / "pixels.rgba").write_bytes(image.tobytes())
        theme_image = Image.open(root / "lib/tests/fixtures/theme-menu-header.png").convert("RGBA")
        theme_image = theme_image.resize((1920, 1080), Image.Resampling.LANCZOS)
        (fixture / "theme-pixels.rgba").write_bytes(theme_image.tobytes())
        env = os.environ.copy()
        for name in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"]:
            env.pop(name, None)
        env["XDG_CACHE_HOME"] = str(fixture / "cache")
        env["XDG_DATA_HOME"] = str(fixture / "data")
        env["WFFP_CLI"] = str(cli)
        env.pop("RUST_LOG", None)
        env["RUST_LOG_STYLE"] = "always"  # A log file should still be plain text.
        log_path = fixture / "hud log.txt"
        log_path.write_text("earlier run\n")
        launcher = str(root / "scripts/wffp-hud")
        command = [launcher, "--verbose", "--log", "hud log.txt", "--game-shortcut", "none", "--test-shortcut-trigger", "Ctrl+F8", "--game-layer-dir", str(layer), "--game-font", str(font_path), "--overlay-theme", "legacy", "--prices", str(fixture / "prices.json"), "--filtered-items", str(fixture / "filtered.json"), "--", sys.executable, str(Path(__file__).resolve()), "--game", tmp, "two words", "-option", "literal*"]
        result = subprocess.run(command, env=env, cwd=tmp, capture_output=True, text=True, timeout=45)
        assert result.returncode == 37, (result.returncode, result.stdout, result.stderr)
        assert "game stdout is preserved" in result.stdout, result.stdout
        assert "game stderr is preserved" in result.stderr, result.stderr
        logs = log_path.read_text()
        assert logs.startswith("earlier run\n"), "existing log was truncated"
        assert "DEBUG lib::ocr" in logs and "Braton Prime Barrel" in logs, logs
        assert "Detected reward: Braton Prime Barrel" in logs, logs
        assert "Detected reward: Rauta Prime Stock" in logs, logs
        assert "Theme test: detected=Equinox" in logs, logs
        assert "Reward timing:" in logs and "Theme test timing:" in logs, logs
        assert "Frame read/decode timing:" in logs and "OCR/HUD timing:" in logs, logs
        assert logs.count("OCR engine initialized in") == 1, "OCR engine reloaded between captures"
        assert "\x1b[" not in logs, "log contains ANSI color escapes"
        assert "game stdout is preserved" not in logs and "game stderr is preserved" not in logs
        session = Path((fixture / "session-path").read_text())
        assert not session.exists(), "session not cleaned up"
        assert not (fixture / "data/applications").exists(), "game mode registered a desktop portal"
        assert "Automatic reward capture requested:" in logs, logs
        assert "Automatic reward capture cancelled by manual action" in logs, logs

        # Logger setup must fail clearly before starting any game.
        result = subprocess.run([launcher, "--log", "missing/log.txt", "--", "not-a-game"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2 and "could not open log file" in result.stderr, result.stderr

        # Fatal application errors also belong in the file without --verbose.
        error_path = fixture / "errors.log"
        result = subprocess.run([launcher, "--log", str(error_path)], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2, result.stderr
        assert "requires COMMAND" in error_path.read_text(), error_path.read_text()
        assert "Configuration:" not in error_path.read_text(), "debug logs enabled by default"

        result = subprocess.run([launcher, "--verbose"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2 and "Configuration:" in result.stderr, result.stderr
    print("Headless game service, automatic reward cycles, OCR, logging, shortcuts, argv and cleanup passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
