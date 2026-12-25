use lib::ocr::reward_image_to_items;
use lib::wfinfo::{FilteredItems, Items, PriceItem};

#[test]
fn reads_equinox_hdr_rewards_including_counted_forma() {
    // Original reference-line and reward-label pixels; the rest of the frame is masked.
    let image = image::load_from_memory(include_bytes!("fixtures/equinox-hdr.png")).unwrap();
    let names = [
        "Lex Prime Receiver",
        "Forma Blueprint",
        "Caliban Prime Blueprint",
        "Kompressa Prime Blueprint",
    ];
    let filtered: FilteredItems = serde_json::from_value(serde_json::json!({
        "errors": [],
        "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
        "ignored_items": {"Forma Blueprint": {"ducats": 0}},
        "eqmt": {"Test": {
            "type": "Primary", "vaulted": false,
            "parts": {
                "Lex Prime Receiver": {"ducats": 15},
                "Caliban Prime Blueprint": {"ducats": 45},
                "Kompressa Prime Blueprint": {"ducats": 15}
            }
        }}
    }))
    .unwrap();
    let prices = names
        .iter()
        .filter(|name| **name != "Forma Blueprint")
        .map(|name| PriceItem {
            name: (*name).into(),
            custom_avg: 10.0,
        })
        .collect();
    let catalog = Items::new(prices, filtered);
    let resized = image.resize_exact(2000, 1125, image::imageops::FilterType::Lanczos3);
    for image in [image, resized] {
        let (items, theme) = reward_image_to_items(&catalog, image, None).unwrap();
        assert_eq!(theme.name, "Equinox");
        assert_eq!(
            items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            names
        );
        assert!(items[1].ignored);
        assert_eq!(items[1].platinum, None);
    }
}

#[test]
fn detects_theme_from_menu_header_with_threshold_ocr() {
    let image = image::load_from_memory(include_bytes!("fixtures/theme-menu-header.png")).unwrap();
    for image in [
        image.clone(),
        image.resize_exact(1920, 1080, image::imageops::FilterType::Lanczos3),
    ] {
        let report =
            lib::ocr::detect_header_theme(&image, lib::util::get_scale(&image).unwrap()).unwrap();
        assert_eq!(report.theme.as_deref(), Some("Equinox"), "{report:?}");
        assert!(report.distance <= 3, "{report:?}");
        assert!(
            lib::ocr::normalize_string(&report.text)
                .to_uppercase()
                .contains("CUSTOMIZE"),
            "{report:?}"
        );
    }
    let blank = image::DynamicImage::new_rgb8(1920, 1080);
    assert!(
        lib::ocr::detect_header_theme(&blank, 1.0)
            .unwrap()
            .theme
            .is_none()
    );
    assert!(lib::ocr::detect_header_theme(&blank, 0.0).is_err());
}

#[test]
fn detects_saturated_hdr_theme_headers() {
    let cases: &[(&str, &[u8])] = &[
        ("Nidus", include_bytes!("fixtures/nidus-hdr-header.png")),
        ("Nidus", include_bytes!("fixtures/nidus-desktop-header.png")),
        (
            "ZephyrHarrier",
            include_bytes!("fixtures/zephyr-hdr-header.png"),
        ),
        ("Stalker", include_bytes!("fixtures/stalker-hdr-header.png")),
        ("Pom2", include_bytes!("fixtures/pom2-hdr-header.png")),
    ];
    for (name, bytes) in cases {
        let image = image::load_from_memory(bytes).unwrap();
        let report =
            lib::ocr::detect_header_theme(&image, lib::util::get_scale(&image).unwrap()).unwrap();
        assert_eq!(
            report.theme.as_deref(),
            Some(*name),
            "expected {name}: {report:?}"
        );
        assert!(report.distance <= 3, "{name}: {report:?}");
    }
}

#[test]
fn reused_engine_does_not_leak_text_between_rewards_headers_and_blank_images() {
    let _session = lib::ocr::OcrSession::default();
    let rewards = image::load_from_memory(include_bytes!("fixtures/equinox-hdr.png")).unwrap();
    let scale = lib::util::get_scale(&rewards).unwrap();
    let theme = lib::theme::DEFAULT_THEMES
        .detect_theme(&rewards, scale)
        .unwrap();
    let parts = lib::ocr::extract_parts(&rewards, theme, scale);
    let expected = lib::ocr::image_to_string(&parts[0]).unwrap();
    assert!(expected.contains("Lex Prime Receiver"), "{expected}");
    let header = image::load_from_memory(include_bytes!("fixtures/nidus-hdr-header.png")).unwrap();
    let report =
        lib::ocr::detect_header_theme(&header, lib::util::get_scale(&header).unwrap()).unwrap();
    assert_eq!(report.theme.as_deref(), Some("Nidus"));
    let blank = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        320,
        70,
        lib::util::FILTER_BACKGROUND,
    ));
    assert!(lib::ocr::image_to_string(&blank).unwrap().is_empty());
    assert_eq!(lib::ocr::image_to_string(&parts[0]).unwrap(), expected);
}

#[test]
fn header_color_evidence_resolves_lotus_and_keeps_white_themes_ambiguous() {
    let _session = lib::ocr::OcrSession::default();
    let cases: &[(&str, &[u8])] = &[
        ("Legacy", include_bytes!("fixtures/legacy-header.png")),
        ("LunarRenewal", include_bytes!("fixtures/lunar-header.png")),
        ("Deadlock", include_bytes!("fixtures/deadlock-a-header.png")),
        ("Deadlock", include_bytes!("fixtures/deadlock-b-header.png")),
        ("Deadlock", include_bytes!("fixtures/deadlock-c-header.png")),
        ("Lotus", include_bytes!("fixtures/lotus-header.png")),
    ];
    let mut deadlock_candidates = None;
    for _ in 0..3 {
        for (expected, bytes) in cases {
            let image = image::load_from_memory(bytes).unwrap();
            let report =
                lib::ocr::detect_header_theme(&image, lib::util::get_scale(&image).unwrap())
                    .unwrap();
            assert!(report.distance <= 3, "{expected}: {report:?}");
            if *expected == "Lotus" {
                assert_eq!(report.theme.as_deref(), Some("Lotus"), "{report:?}");
            } else {
                assert!(
                    report.theme.is_none(),
                    "OCR must not break a color tie: {report:?}"
                );
                assert!(
                    report.candidates.iter().any(|name| name == expected),
                    "{expected}: {report:?}"
                );
                if *expected == "Deadlock" {
                    if let Some(previous) = &deadlock_candidates {
                        assert_eq!(
                            previous, &report.candidates,
                            "moving background changed candidates"
                        );
                    }
                    deadlock_candidates = Some(report.candidates);
                }
            }
        }
    }
}

#[test]
fn header_sampling_ignores_avatar_colors_and_moving_backgrounds() {
    let source = image::load_from_memory(include_bytes!("fixtures/lotus-header.png"))
        .unwrap()
        .to_rgb8();
    let scale = source.height() as f32 / 1080.0;
    let (x, y, w, h) = (
        (187.5 * scale) as u32,
        (45.0 * scale) as u32,
        (675.0 * scale) as u32,
        (45.0 * scale) as u32,
    );
    let colors = [image::Rgb([26, 255, 255]), image::Rgb([255; 3])];
    for background in [[15u8, 25, 65], [110, 0, 0], [25, 70, 90]] {
        let mut image = image::RgbImage::new(source.width(), source.height());
        for yy in y..y + h {
            for xx in x..x + w {
                let pixel = *source.get_pixel(xx, yy);
                let is_text = colors.iter().any(|color| {
                    pixel
                        .0
                        .iter()
                        .zip(color.0)
                        .map(|(a, b)| u32::from(a.abs_diff(b)))
                        .sum::<u32>()
                        <= 96
                });
                let gradient = ((xx + yy) % 20) as u8;
                image.put_pixel(
                    xx,
                    yy,
                    if is_text {
                        pixel
                    } else {
                        image::Rgb(background.map(|channel| channel + gradient))
                    },
                );
            }
        }
        // The old reference near the avatar must not determine header colors.
        for yy in 80..100 {
            for xx in 100..120 {
                image.put_pixel(xx, yy, image::Rgb([255, 0, 0]));
            }
        }
        let report = lib::ocr::detect_header_theme(&image.into(), scale).unwrap();
        assert_eq!(report.theme.as_deref(), Some("Lotus"), "{report:?}");
        assert!(report.distance <= 3, "{report:?}");
    }
}

#[test]
fn tells_the_reward_screen_from_the_relic_selection_by_its_title() {
    let title = |png: &[u8], height: f32| {
        let header = image::load_from_memory(png).unwrap().to_rgb8();
        lib::ocr::screen_title(&header, height / 2.0 / 1080.0).unwrap()
    };
    let rewards = title(include_bytes!("fixtures/fissure-rewards-title.png"), 1440.0);
    assert!(lib::ocr::is_reward_title(&rewards), "{rewards:?}");
    let relics = title(include_bytes!("fixtures/fissure-relics-title.png"), 1125.0);
    assert!(relics.contains("SELECT"), "{relics:?}");
    assert!(!lib::ocr::is_reward_title(&relics), "{relics:?}");
    assert_eq!(
        lib::ocr::screen_title(&image::RgbImage::new(340, 24), 0.5).unwrap(),
        ""
    );
}
