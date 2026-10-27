//! The embedded fonts: Geist and Geist Mono (SIL OFL 1.1, `assets/fonts/OFL.txt`), the
//! families of `--sans` and `--mono` in `tokens.css`. TS bundled the variable WOFF2 files from
//! npm; GPUI loads TrueType, so the static weights the stylesheet uses are embedded (Regular,
//! Medium, Semibold and Bold; Mono without Bold). No font is loaded from the network or the
//! system.

use std::borrow::Cow;

use gpui::App;

/// The sans-serif family (`--sans`).
pub const SANS: &str = "Geist";
/// The monospace family (`--mono`).
pub const MONO: &str = "Geist Mono";

/// The embedded font files.
pub const FILES: [&[u8]; 7] = [
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
];

/// Registers the embedded fonts with GPUI's text system. A failure is logged and the system
/// fallback fonts are used.
pub fn register(cx: &mut App) {
    let fonts = FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        tracing::warn!(error = %error, "ui.fonts.registerFailed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `bytes` contains `text` in ASCII or in UTF-16BE (the `name` table encodings).
    fn names(bytes: &[u8], text: &str) -> bool {
        let ascii = text.as_bytes();
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        bytes.windows(ascii.len()).any(|w| w == ascii)
            || bytes.windows(utf16.len()).any(|w| w == utf16.as_slice())
    }

    #[test]
    fn the_embedded_files_are_truetype_geist_and_geist_mono() {
        for (i, bytes) in FILES.iter().enumerate() {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "file {i} is not TrueType");
            assert!(names(bytes, SANS), "file {i}");
        }
        assert_eq!(FILES.iter().filter(|b| names(b, MONO)).count(), 3);
    }
}
