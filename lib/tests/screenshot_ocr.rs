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
