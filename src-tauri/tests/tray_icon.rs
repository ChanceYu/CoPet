use copet_lib::tray_icon_asset_for_os;

#[test]
fn windows_and_linux_use_full_color_non_template_tray_icon_while_macos_uses_template_mask() {
    let (mac_bytes, mac_as_template) = tray_icon_asset_for_os("macos");
    assert!(
        mac_as_template,
        "macOS menu bar tray icon must enable template mode"
    );
    let mac_rgba = image::load_from_memory(mac_bytes)
        .expect("decode macOS tray.png")
        .to_rgba8();
    assert_eq!(mac_rgba.dimensions(), (36, 36));
    assert!(
        mac_rgba
            .pixels()
            .filter(|px| px.0[3] > 0)
            .all(|px| px.0[0] == px.0[1] && px.0[1] == px.0[2]),
        "macOS tray template icon should stay monochrome"
    );

    for os in ["windows", "linux"] {
        let (color_bytes, as_template) = tray_icon_asset_for_os(os);
        assert!(
            !as_template,
            "{os} does not auto-tint template masks and must disable icon_as_template"
        );
        let rgba = image::load_from_memory(color_bytes)
            .expect("decode tray-color.png")
            .to_rgba8();
        let (width, height) = rgba.dimensions();
        assert_eq!((width, height), (64, 64));
        assert_eq!(
            width % 32,
            0,
            "Windows CreateIcon monochrome AND-mask scanlines align cleanly on 32-px multiples"
        );
        assert_eq!(
            rgba.get_pixel(0, 0).0[3],
            0,
            "{os} tray icon corners must remain transparent"
        );

        let blue_brand_pixels = rgba
            .pixels()
            .filter(|px| {
                let [r, _g, b, a] = px.0;
                a >= 200 && b >= 180 && b.saturating_sub(r) >= 80
            })
            .count();
        let white_face_pixels = rgba
            .pixels()
            .filter(|px| {
                let [r, g, b, a] = px.0;
                a >= 200 && r >= 220 && g >= 220 && b >= 220
            })
            .count();

        assert!(
            blue_brand_pixels > 200,
            "{os} tray icon must contain CoPet brand blue pixels instead of a black mask (got {blue_brand_pixels})"
        );
        assert!(
            white_face_pixels > 100,
            "{os} tray icon must preserve bright facial highlights (got {white_face_pixels})"
        );
    }

    let lib_source = include_str!("../src/lib.rs");
    let install_body = lib_source
        .split("fn install_tray_menu")
        .nth(1)
        .and_then(|rest| rest.split("\nfn ").next())
        .expect("install_tray_menu body should exist");
    assert!(
        install_body.contains("tray_icon_asset_for_os(std::env::consts::OS)")
            && install_body.contains(".icon_as_template(tray_icon_as_template)"),
        "install_tray_menu must select tray icon bytes and template mode via tray_icon_asset_for_os"
    );
}
