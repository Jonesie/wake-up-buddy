//! The twin-bell alarm clock icon, for the tray, the window and the taskbar.

const PNGS: [&[u8]; 3] = [include_bytes!("../assets/icon-32.png"), include_bytes!("../assets/icon-64.png"), include_bytes!("../assets/icon-128.png")];
const SVG: &str = include_str!("../assets/wake-up-buddy.svg");

fn rgba(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png).expect("embedded icon is a valid PNG").to_rgba8()
}

/// Tray icons in every size: ARGB32, big-endian, as StatusNotifierItem wants.
pub fn tray_pixmaps() -> Vec<ksni::Icon> {
    PNGS.iter()
        .map(|png| {
            let img = rgba(png);
            let data = img.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            ksni::Icon { width: img.width() as i32, height: img.height() as i32, data }
        })
        .collect()
}

/// The window's own icon.
pub fn window_icon() -> eframe::egui::IconData {
    let img = rgba(PNGS[2]);
    eframe::egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() }
}

/// So the taskbar shows the clock: a desktop entry matching the window's
/// app id, and the icon it names. Rewritten only when different.
pub fn install_desktop_entry() {
    let Some(data) = dirs::data_dir() else { return };
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "wake-up-buddy".into());
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Wake Up Buddy\nComment=Wakes you if you doze off at your desk\nExec={exe} window\nIcon=wake-up-buddy\nCategories=Utility;\nStartupWMClass=wake-up-buddy\n"
    );
    for (path, text) in [
        (data.join("icons/hicolor/scalable/apps/wake-up-buddy.svg"), SVG.to_string()),
        (data.join("applications/wake-up-buddy.desktop"), entry),
    ] {
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
            continue;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("icon: can't write {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_decode_in_three_sizes() {
        let t = tray_pixmaps();
        assert_eq!(t.iter().map(|i| i.width).collect::<Vec<_>>(), vec![32, 64, 128]);
        for i in &t {
            assert_eq!(i.data.len(), (i.width * i.height * 4) as usize);
        }
        // corners are transparent, the middle (clock face) is opaque
        let big = &t[2];
        assert_eq!(big.data[0], 0);
        let mid = ((64 * 128 + 64) * 4) as usize;
        assert_eq!(big.data[mid], 255);
        assert_eq!(window_icon().rgba.len(), 128 * 128 * 4);
    }
}
