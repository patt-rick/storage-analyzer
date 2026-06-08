//! Maps a file extension to a human category for the by-type breakdown.

pub fn categorize(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg" => "Video",
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" => "Audio",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tiff" | "svg" | "heic" | "raw" => {
            "Images"
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt"
        | "csv" => "Documents",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => "Archives",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cpp" | "h" | "hpp" | "java" | "go"
        | "rb" | "php" | "cs" | "html" | "css" | "json" | "toml" | "yaml" | "yml" => "Code",
        "exe" | "msi" | "dll" | "bat" | "cmd" | "sys" | "msix" | "appx" => "Executables",
        _ => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::categorize;

    #[test]
    fn known_extensions_map_to_categories() {
        assert_eq!(categorize("mp4"), "Video");
        assert_eq!(categorize("MKV"), "Video"); // case-insensitive
        assert_eq!(categorize("jpg"), "Images");
        assert_eq!(categorize("pdf"), "Documents");
        assert_eq!(categorize("zip"), "Archives");
        assert_eq!(categorize("rs"), "Code");
        assert_eq!(categorize("exe"), "Executables");
        assert_eq!(categorize("mp3"), "Audio");
    }

    #[test]
    fn unknown_extension_is_other() {
        assert_eq!(categorize("xyzzy"), "Other");
        assert_eq!(categorize(""), "Other");
    }
}
