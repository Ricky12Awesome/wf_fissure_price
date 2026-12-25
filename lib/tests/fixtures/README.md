`equinox-hdr.png` retains the UI reference line and reward-label pixels from the
reported 2560×1440 Equinox/HDR screenshot, at their original positions. All other
pixels are masked. It covers a counted Forma reward, imperfect Caliban OCR,
two-line Kompressa text, and theme detection after HDR brightens the UI.

`theme-menu-header.png` retains only the reference color and top header of the
provided 2000×1125 Equinox theme-menu screenshot. It exercises the live version
of `examples/theme_threshold.rs` without retaining the menu grid or account data.

`nidus-hdr-header.png` retains the Nidus top header and a small UI reference
color patch from the actual 2560×1440 OCR frame captured under HDR.
`nidus-desktop-header.png` retains the same regions from the provided 2000×1125
desktop screenshot. Both preserve original dimensions and mask every other
pixel black, including player, account, and currency details.

`legacy-header.png`, `lunar-header.png`, `deadlock-{a,b,c}-header.png`, and
`lotus-header.png` retain only the title after the `+` from the six reported
2000×1125 screenshots, including the background behind the title. Everything
outside that rectangle is black. They cover white/yellow HDR color ambiguity,
three captures of the same Deadlock title against changing background effects,
and cyan/white Lotus text previously mislabeled Conquera. The hovered/selected
menu tile is not used as evidence by the detector.

`zephyr-hdr-header.png`, `stalker-hdr-header.png`, and `pom2-hdr-header.png`
retain the scaled top header and a small UI reference color patch from their
provided 2000×1125 HDR screenshots. All other pixels are masked black.

`fissure-rewards-title.png` and `fissure-relics-title.png` are the titles of the reward
screen and the relic selection as the Vulkan layer samples them: every second pixel of a
2560×1440 and a 2000×1125 frame. The avatars before the title are masked black. The
translucent reward title is the least readable one of the available screenshots.
