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


def game(fixture):
    assert sys.argv[3:] == ["two words", "-option", "literal*"], sys.argv
    session = Path(os.environ["WFFP_SESSION"])
    (fixture / "session-path").write_text(str(session))
    assert os.environ["WFFP_GAME_SHORTCUT"] == "none"
    assert "VK_LAYER_WFFP_hud" in os.environ["VK_INSTANCE_LAYERS"].split(":")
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
        frame = b"WFF1" + struct.pack("<IIQ", 1920, 1080, request) + pixels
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
        if toggle_count == 1:
            toggle_path.write_text("2")
            wait_for(lambda: not hud_path.exists() and capture_path.read_text() == "0", "toggle closes HUD")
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
        prices = [{"name": "Braton Prime Barrel", "custom_avg": 12}]
        filtered = {"errors": [], "relics": {k: {} for k in ["Lith", "Meso", "Neo", "Axi"]}, "ignored_items": {}, "eqmt": {"Test": {"type": "Primary", "vaulted": False, "parts": {"Braton Prime Barrel": {"ducats": 15}}}}}
        (fixture / "prices.json").write_text(json.dumps(prices))
        (fixture / "filtered.json").write_text(json.dumps(filtered))
        image = Image.new("RGBA", (1920, 1080), (0, 0, 0, 255))
        draw = ImageDraw.Draw(image)
        font_path = next(p for p in [Path("/usr/share/fonts/TTF/DejaVuSans.ttf"), Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")] if p.exists())
        font = ImageFont.truetype(str(font_path), 21)
        image.putpixel((105, 85), (255, 255, 255, 255))
        for player in range(4):
            text = "Braton Prime Barrel"
            x = 480 + player * 240 + (240 - draw.textlength(text, font=font)) / 2
            draw.text((x, 433), text, font=font, fill="white")
        (fixture / "pixels.rgba").write_bytes(image.tobytes())
        env = os.environ.copy()
        for name in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"]:
            env.pop(name, None)
        env["XDG_CACHE_HOME"] = str(fixture / "cache")
        env["XDG_DATA_HOME"] = str(fixture / "data")
        command = [str(cli), "--overlay-method", "game", "--game-shortcut", "none", "--game-layer-dir", str(layer), "--game-font", str(font_path), "--overlay-theme", "legacy", "--prices", str(fixture / "prices.json"), "--filtered-items", str(fixture / "filtered.json"), "--", sys.executable, str(Path(__file__).resolve()), "--game", tmp, "two words", "-option", "literal*"]
        result = subprocess.run(command, env=env, cwd=tmp, capture_output=True, text=True, timeout=45)
        assert result.returncode == 37, (result.returncode, result.stdout, result.stderr)
        session = Path((fixture / "session-path").read_text())
        assert not session.exists(), "session not cleaned up"
        assert not (fixture / "data").exists(), "game mode registered a desktop portal"
    print("Headless game service, actual OCR, shortcut toggles, argv, cleanup and exit status passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
