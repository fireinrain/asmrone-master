use std::path::Path;

/// Audio/video suffixes that count as playable media.
///
/// The Python client includes video containers because some works ship only
/// video; we keep the same set so "has audio" detection stays faithful.
pub const MEDIA_SUFFIXES: &[&str] = &[
    ".mp3", ".wav", ".m4a", ".flac", ".wma", ".mp4", ".mkv", ".avi", ".wmv",
];

/// Characters the Python client replaces with underscores because they are
/// illegal in Windows paths.
const ILLEGAL: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Replace illegal path characters so a remote track title is safe on disk.
pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| if ILLEGAL.contains(&c) { '_' } else { c })
        .collect()
}

/// True when a path has one of the known media suffixes (case-insensitive).
pub fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            let dotted = format!(".{}", ext.to_ascii_lowercase());
            MEDIA_SUFFIXES.contains(&dotted.as_str())
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_illegal_characters() {
        assert_eq!(
            sanitize_filename(r#"a/b:c*d?e"f<g>h|i\j"#),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(sanitize_filename("正常名称.mp3"), "正常名称.mp3");
    }

    #[test]
    fn detects_media_suffixes() {
        assert!(is_media_file(Path::new("track.MP3")));
        assert!(is_media_file(Path::new("video.mkv")));
        assert!(!is_media_file(Path::new("cover.jpg")));
        assert!(!is_media_file(Path::new("noext")));
    }
}
