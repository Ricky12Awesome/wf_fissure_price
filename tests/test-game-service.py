#!/usr/bin/env python3
"""Windowless CLI/OCR/layer-protocol integration using a simulated game process.

Usage: tests/test-game-service.py [path/to/wffp-cli] [layer-build-directory]
Requires Pillow, an English Tesseract model and DejaVu Sans. No display or portal.
"""
import json
import os
from pathlib import Path
import shutil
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
    inventory = Path(os.environ["XDG_CONFIG_HOME"]) / "WFHelper/api-helper/inventory.json"
    inventory.parent.mkdir(parents=True)
    for toggle_count in [1, 3]:
        # The second capture should see WFHelper update without a restart.
        if toggle_count == 3:
            inventory.write_text(json.dumps({
                "Recipes": [], "MiscItems": [{
                    "ItemType": "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeBarrel",
                    "ItemCount": 2,
                }, {
                    "ItemType": "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeReceiver",
                    "ItemCount": 1,
                }],
                "LongGuns": [{"ItemType": "/Lotus/Weapons/Tenno/Rifle/BratonPrime"}],
            }))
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
        assert (fw, fh, w, h) == (1920, 1080, 960, 256), (fw, fh, w, h)
        assert x + w <= fw and y + h <= fh
        assert len(hud) == 28 + w * h * 4
        assert any(hud[28 + c::4] != bytes(len(hud[28 + c::4])) for c in range(3))
        # A missing name gets only a header. The priced part after it must
        # retain its own column even though it is absent from filtered_items.
        def has_details(column):
            return any(hud[28 + (y * w + x) * 4]
                       for y in range(50, h)
                       for x in range(column * 240, (column + 1) * 240))
        assert [has_details(i) for i in range(4)] == [True, False, True, True]
        def section(x, y, width, height):
            return b"".join(hud[28+(row*w+x)*4:28+(row*w+x+width)*4]
                            for row in range(y, y+height))
        # The Legacy theme's accent takes priority even for an owned reward.
        accent = bytes((232, 213, 93, 255))
        silver = bytes((120, 135, 154, 255))
        green = bytes((111, 225, 175, 255))
        # Measure away from the center tab on the highest-priced card.
        assert section(60, 2, 1, 1) == silver  # Braton
        assert section(60, 3, 1, 1) != silver
        assert section(540, 2, 1, 3) == accent * 3  # Rauta, highest price
        assert section(540, 5, 1, 1) != accent
        assert section(600, 5, 1, 1) == accent  # center tab
        # Only Rauta has a tinted fill. Both Braton cards retain the base color.
        assert section(10, 55, 1, 1) == section(730, 55, 1, 1)
        assert section(10, 55, 1, 1) != section(490, 55, 1, 1)
        assert section(93, 150, 1, 1) == accent  # offered barrel
        assert section(147, 150, 1, 1) == (green if toggle_count == 3 else silver)
        status = section(15, 112, 210, 30)
        parts = section(15, 148, 210, 65)
        prices = section(15, 55, 210, 45)
        if toggle_count == 1:
            initial = (status, parts, prices)
            toggle_path.write_text("2")
            wait_for(lambda: not hud_path.exists() and capture_path.read_text() == "0", "toggle closes HUD")
        else:
            assert status != initial[0] and parts != initial[1]
            assert prices == initial[2]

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
    wait_for(lambda: hud_path.exists() and struct.unpack("<6I", hud_path.read_bytes()[4:28])[2:4] == (960, 256), "reward HUD after theme test")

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

    def send_reward_frame(request, source="pixels.rgba"):
        temp.write_bytes(region_frame((fixture / source).read_bytes(), request))
        temp.replace(session / f"frame-{pid}")
        wait_for(hud_path.exists, "automatic reward HUD")

    def choice_frame(request, *selected):
        assert (session / f"track-{pid}").read_text() == f"{request} 4"
        message = bytearray(b"WFF2" + struct.pack("<IIQI", 1920, 1080, request, 4))
        for slot in range(4):
            right = 720 + 240 * slot
            message.extend(struct.pack("<4I", right - 38, 218, 40, 40))
            for y in range(-2, 38):
                for x in range(38, -2, -1):
                    marker = slot in selected and x >= 3 and y >= 3 and x + y <= 33
                    message.extend(bytes((240, 206, 105, 255) if marker else (35, 27, 35, 255)))
        temp.write_bytes(message)
        temp.replace(session / f"choice-{pid}")

    def stock_border():
        # Owned stock on the first card (Braton Prime Barrel).
        hud = hud_path.read_bytes()
        start = 28 + (150 * 960 + 201) * 4
        return hud[start:start+4]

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
    send_reward_frame(request, "stock.rgba")
    assert stock_border() == silver
    choice_frame(request, 2)  # initially on Rauta
    append_log("ProjectionRewardChoice.lua: Got rewards", "ProjectionsCountdown.lua: Relic timer closed")
    time.sleep(0.25)
    assert hud_path.exists() and capture_request() == request, "duplicate/generic timers cleared the HUD"
    choice_frame(request, 3)  # switched to the Braton stock before expiry
    # The UI vanishes before Proton flushes the selection event.
    for _ in range(3):
        time.sleep(0.15)
        choice_frame(request)
    wait_for(lambda: not (session / f"track-{pid}").exists(), "stop sampling after the screen disappears")
    time.sleep(1)
    append_log("ProjectionRewardChoice.lua: Selection countdown done", "ProjectionRewardChoice.lua: Relic reward screen shut down")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "reward selection closes HUD")

    # The game buffers its log, so the end of the selection can be reported seconds
    # late. The HUD must not stay up until then, covering the next relic selection.
    append_log(
        "100.000 Script [Info]: ProjectionRewardChoice.lua: Got rewards",
        "112.000 Net [Info]: the newest line dates this block",
    )
    request = wait_for(capture_request, "capture from a late block")
    send_reward_frame(request)
    wait_for(lambda: not hud_path.exists() and not capture_request(), "close without a log entry")
    append_log(
        "115.000 Script [Info]: ProjectionRewardChoice.lua: Selection countdown done",
        "115.000 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down",
    )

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
    assert stock_border() == green, "last pick missing from another reward in the same set"
    before_sync = hud_path.read_bytes()
    choice_frame(request, 0, 3)  # ambiguous, must not count a barrel
    append_log("ProjectionRewardChoice.lua: Selection countdown done")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "second automatic cycle closes")

    saved = inventory.read_text()
    synced = json.loads(saved)
    synced["MiscItems"].append({
        "ItemType": "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeStock", "ItemCount": 1,
    })
    inventory.write_text(json.dumps(synced))
    append_log("ProjectionRewardChoice.lua: Got rewards")
    request = wait_for(capture_request, "capture after inventory sync")
    send_reward_frame(request)
    assert hud_path.read_bytes() == before_sync, "sync double counted or ambiguous choice was credited"
    choice_frame(request, 0)
    append_log("ProjectionRewardChoice.lua: Reward choice force closed")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "force close")

    inventory.write_text(saved)
    toggle_path.write_text("early")
    request = wait_for(capture_request, "manual capture before buffered log entry")
    send_reward_frame(request, "stock.rgba")
    assert stock_border() == silver, "synced counts did not take precedence"
    choice_frame(request, 3)
    append_log("ProjectionRewardChoice.lua: Got rewards", "ProjectionRewardChoice.lua: Selection countdown done", "Sys [Info]: EOM missionLocationUnlocked=1")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "mission end")

    # Manual actions supersede a pending automatic request, including close.
    log_path = Path(os.environ["WFFP_LOG_FILE"])
    scheduled = log_path.read_text().count("Automatic reward capture scheduled")
    append_log("ProjectionRewardChoice.lua: Got rewards")
    wait_for(lambda: log_path.read_text().count("Automatic reward capture scheduled") > scheduled, "automatic scheduling before manual action")
    toggle_path.write_text("5")
    request = wait_for(capture_request, "manual capture during automatic delay")
    send_reward_frame(request)
    assert stock_border() == silver, "previous mission carried over"
    assert log_path.read_text().count("Recorded selected reward for this mission") == 2
    toggle_path.write_text("6")
    wait_for(lambda: not hud_path.exists() and not capture_request(), "manual close during automatic delay")
    time.sleep(1.7)
    assert not hud_path.exists() and not capture_request(), "automatic delay overrode manual close"
    append_log("ProjectionRewardChoice.lua: Selection countdown done")
    title_scenarios(fixture, session, append_log, capture_request, send_reward_frame, choice_frame)
    return 37


def title_scenarios(fixture, session, append_log, capture_request, send_reward_frame, choice_frame):
    """The screen title alone opens and closes the HUD, whatever EE.log says and when."""
    pid = os.getpid()
    hud_path = session / f"hud-{pid}"
    log_path = Path(os.environ["WFFP_LOG_FILE"])
    assert (session / "watch").read_text() == "500"

    def send_title(name, count=1):
        # Every other pixel of the header, as sampled by the layer.
        for _ in range(count):
            temp = session / "title.tmp"
            temp.write_bytes(b"WFF2" + struct.pack("<IIQI4I", 960, 540, 0, 1, 92, 21, 340, 24)
                             + (fixture / f"title-{name}.rgba").read_bytes())
            temp.replace(session / f"title-{pid}")
            time.sleep(0.2)

    def later_request(request, description):
        return wait_for(lambda: capture_request() > request and capture_request(), description)

    def closed():
        return not hud_path.exists() and not capture_request()

    send_title("relics", 3)
    time.sleep(1.2)
    assert closed(), "opened on the relic selection"
    started = time.monotonic()
    send_title("rewards")
    request = wait_for(capture_request, "capture without a log entry")
    assert (session / "watch").read_text() == "250", "a closing screen should be noticed soon"
    assert time.monotonic() - started >= 0.95, "captured before the rewards can be there"
    # The rewards are not there yet.
    message = region_frame(bytes(1920 * 1080 * 4), request)
    temp = session / "frame.tmp"
    temp.write_bytes(message)
    temp.replace(session / f"frame-{pid}")
    request = later_request(request, "another capture after an unreadable one")
    send_reward_frame(request)
    # One reward is missing. The others stay up while it is being read again.
    first = hud_path.read_bytes()
    for _ in range(2):
        request = later_request(request, "another capture after an incomplete one")
        assert hud_path.read_bytes() == first, "incomplete prices were hidden"
        assert (session / f"track-{pid}").read_text() == f"{request} 4", "choice is no longer tracked"
        send_reward_frame(request)
        time.sleep(0.2)
        assert hud_path.read_bytes() == first, "equally incomplete prices were replaced"
    request = later_request(request, "last capture after an incomplete one")
    send_reward_frame(request, "complete.rgba")
    wait_for(lambda: hud_path.read_bytes() != first, "complete prices")
    time.sleep(0.8)
    assert capture_request() == request, "complete rewards were read again"

    # The log catches up, then the player picks the barrel and the screen closes.
    append_log("ProjectionRewardChoice.lua: Got rewards")
    time.sleep(0.2)
    choice_frame(request, 0)
    time.sleep(0.15)
    for _ in range(3):
        choice_frame(request)
        time.sleep(0.15)
    send_title("blank")
    assert hud_path.exists(), "one unreadable title closed the HUD"
    send_title("rewards")
    send_title("relics")
    assert hud_path.exists(), "one unreadable title closed the HUD"
    send_title("relics")
    wait_for(closed, "HUD closes with the screen")
    wait_for(lambda: (session / "watch").read_text() == "500", "normal title interval")
    recorded = log_path.read_text().count("Recorded selected reward for this mission")
    append_log("ProjectionRewardChoice.lua: Selection countdown done")
    wait_for(lambda: log_path.read_text().count("Recorded selected reward for this mission") > recorded, "pick credited after the screen closed")

    # A close by the player is final for this screen, even if the log reports it later.
    send_title("rewards")
    request = wait_for(capture_request, "capture on the next screen")
    send_reward_frame(request)
    (session / f"toggle-{pid}").write_text("close")
    wait_for(closed, "manual close")
    append_log("ProjectionRewardChoice.lua: Got rewards")
    send_title("rewards")
    time.sleep(1.7)
    assert closed(), "a late log entry overrode the manual close"
    send_title("blank", 3)

    # Without a readable title, the log still opens the HUD, and the titles are kept.
    append_log("ProjectionRewardChoice.lua: Selection countdown done", "ProjectionRewardChoice.lua: Got rewards")
    send_reward_frame(wait_for(capture_request, "capture from the log"))
    append_log("ProjectionRewardChoice.lua: Selection countdown done")
    wait_for(closed, "close from the log")


def lost_session_game(fixture):
    """The HUD's files vanish; the game must neither be killed nor notice."""
    log_path = fixture / "lost session.log"
    ee_log = Path(os.environ["STEAM_COMPAT_DATA_PATH"]) / "pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log"
    wait_for(lambda: f"Watching reward events in {ee_log}" in log_path.read_text(), "EE.log in the game's Steam library")
    shutil.rmtree(os.environ["WFFP_SESSION"])
    wait_for(lambda: "Reward HUD disabled, the game keeps running" in log_path.read_text(), "HUD shutdown")
    time.sleep(0.5)
    print("game survived", flush=True)
    return 41


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--game":
        return game(Path(sys.argv[2]))
    if len(sys.argv) > 1 and sys.argv[1] == "--lost-session-game":
        return lost_session_game(Path(sys.argv[2]))
    from PIL import Image, ImageDraw, ImageFont
    root = Path(__file__).resolve().parent.parent
    cli = Path(sys.argv[1] if len(sys.argv) > 1 else root / "target/debug/wffp-cli").resolve()
    layer = Path(sys.argv[2] if len(sys.argv) > 2 else root / "target/layer").resolve()
    with tempfile.TemporaryDirectory(prefix="wffp-service-test-") as tmp:
        fixture = Path(tmp)
        prices = [{"name": "Braton Prime Barrel", "custom_avg": 12},
                  {"name": "Braton Prime Stock", "custom_avg": 8},
                  {"name": "Braton Prime Set", "custom_avg": 42},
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
        draw.rectangle((1200, 412, 1439, 459), fill="black")
        text = "Braton Prime Stock"
        draw.text((1200 + (240 - draw.textlength(text, font=font)) / 2, 433), text, font=font, fill="white")
        (fixture / "stock.rgba").write_bytes(image.tobytes())
        draw.rectangle((720, 412, 959, 459), fill="black")
        text = "Rauta Prime Stock"
        draw.text((720 + (240 - draw.textlength(text, font=font)) / 2, 433), text, font=font, fill="white")
        (fixture / "complete.rgba").write_bytes(image.tobytes())
        title_font = ImageFont.truetype(str(font_path), 32)
        for name, text in [("rewards", "VOID FISSURE/REWARDS"), ("relics", "VOID FISSURE/SELECT RELIC"), ("blank", "")]:
            title = Image.new("RGBA", (680, 48), (20, 24, 40, 255))
            ImageDraw.Draw(title).text((90, 4), text, font=title_font, fill=(200, 190, 140))
            (fixture / f"title-{name}.rgba").write_bytes(title.resize((340, 24), Image.Resampling.NEAREST).tobytes())
        theme_image = Image.open(root / "lib/tests/fixtures/theme-menu-header.png").convert("RGBA")
        theme_image = theme_image.resize((1920, 1080), Image.Resampling.LANCZOS)
        (fixture / "theme-pixels.rgba").write_bytes(theme_image.tobytes())
        env = os.environ.copy()
        for name in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "STEAM_COMPAT_DATA_PATH"]:
            env.pop(name, None)
        env["XDG_CONFIG_HOME"] = str(fixture / "config")
        env["XDG_CACHE_HOME"] = str(fixture / "cache")
        env["XDG_DATA_HOME"] = str(fixture / "data")
        env["XDG_STATE_HOME"] = str(fixture / "state")
        env["WFFP_CLI"] = str(cli)
        env.pop("RUST_LOG", None)
        env["RUST_LOG_STYLE"] = "always"  # A log file should still be plain text.
        log_path = fixture / "hud log.txt"
        log_path.write_text("earlier run\n")
        launcher = str(root / "scripts/wffp-hud")
        data = ["--prices", str(fixture / "prices.json"), "--filtered-items", str(fixture / "filtered.json")]
        command = [launcher, "--verbose", "--log", "hud log.txt", "--debug-dir", "debug pictures", "--game-shortcut", "none", "--test-shortcut-trigger", "Ctrl+F8", "--game-layer-dir", str(layer), "--game-font", str(font_path), "--overlay-theme", "legacy", *data, "--", sys.executable, str(Path(__file__).resolve()), "--game", tmp, "two words", "-option", "literal*"]
        result = subprocess.run(command, env=env, cwd=tmp, capture_output=True, text=True, timeout=60)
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
        last_seen = (fixture / "state/wffp/last-seen.toml").read_text()
        assert 'display = "x11"' in last_seen and "theme = " in last_seen, last_seen
        assert "Automatic reward capture cancelled by manual action" in logs, logs
        assert "Reward screen recognized by its title" in logs, logs
        assert "title was not recognized" in logs, logs
        names = [path.name.split("-", 2)[2] for path in sorted((fixture / "debug pictures").iterdir())]
        for name in ["unreadable.png", "3of4.png", "4of4.png", "titles-closed.png", "titles-missed.png"]:
            assert any(picture.endswith(name) for picture in names), (name, names)
        for path in (fixture / "debug pictures").iterdir():
            assert f"Saving debug picture {path.name}" in logs, path
            with Image.open(path) as picture:
                picture.load()
                assert "capture" not in path.name or picture.size == (1920, 1080), (path, picture.size)

        # Neither a missing portal nor losing the session may end the game. The
        # game can also be installed in a Steam library on another drive.
        lost_log = fixture / "lost session.log"
        command = [launcher, "--verbose", "--log", str(lost_log), "--game-shortcut", "portal", "--game-layer-dir", str(layer), "--game-font", str(font_path), *data, "--", sys.executable, str(Path(__file__).resolve()), "--lost-session-game", tmp]
        no_portal = {"DBUS_SESSION_BUS_ADDRESS": "unix:path=" + str(fixture / "no-bus"), "STEAM_COMPAT_DATA_PATH": str(fixture / "library/steamapps/compatdata/230410")}
        result = subprocess.run(command, env=env | no_portal, cwd=tmp, capture_output=True, text=True, timeout=30)
        assert result.returncode == 41, (result.returncode, result.stdout, result.stderr, lost_log.read_text())
        assert "game survived" in result.stdout, result.stdout
        assert "Portal shortcuts are unavailable" in lost_log.read_text(), lost_log.read_text()

        # Logger setup must fail clearly before starting any game.
        result = subprocess.run([launcher, "--log", "missing/log.txt", "--", "not-a-game"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2 and "could not open log file" in result.stderr, result.stderr

        # Fatal application errors also belong in the file without --verbose.
        error_path = fixture / "errors.log"
        result = subprocess.run([launcher, "--log", str(error_path)], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2, result.stderr
        assert "requires COMMAND" in error_path.read_text(), error_path.read_text()
        assert "Configuration:" not in error_path.read_text(), "debug logs enabled by default"

        # A debug directory alone is enough to get a complete log.
        result = subprocess.run([launcher, "--debug-dir", "new/debug"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2, result.stderr
        assert "Configuration:" in (fixture / "new/debug/wffp.log").read_text()
        (fixture / "file").touch()
        result = subprocess.run([launcher, "--debug-dir", "file/debug"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2 and "could not create debug directory" in result.stderr, result.stderr

        result = subprocess.run([launcher, "--verbose"], env=env, cwd=tmp, capture_output=True, text=True, timeout=10)
        assert result.returncode == 2 and "Configuration:" in result.stderr, result.stderr
    print("Headless game service, reward cycles, mission inventory, OCR, logging, shortcuts, argv and cleanup passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
