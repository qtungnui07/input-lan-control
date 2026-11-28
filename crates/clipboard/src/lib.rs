//! Windows clipboard integration.
//!
//! A dedicated STA thread owns a message-only window that listens for
//! `WM_CLIPBOARDUPDATE`. Local changes are read and handed to a callback
//! (text, HTML, image, or a list of copied/cut files). Content from peers is
//! written back on the same thread; remote *files* are exposed as virtual
//! files (`FileGroupDescriptorW` + `FileContents`) so Explorer pulls the bytes
//! over the network only when the user pastes.

#[cfg(windows)]
mod dataobject;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::*;

/// Windows "HTML Format" helpers (platform-neutral, tested everywhere).
pub mod html {
    /// Extract the fragment between `<!--StartFragment-->` and
    /// `<!--EndFragment-->` from a CF_HTML payload, for logging/previews.
    pub fn fragment(cf_html: &str) -> &str {
        let start = cf_html
            .find("<!--StartFragment-->")
            .map(|i| i + "<!--StartFragment-->".len());
        let end = cf_html.find("<!--EndFragment-->");
        match (start, end) {
            (Some(s), Some(e)) if s <= e => &cf_html[s..e],
            _ => cf_html,
        }
    }
}

/// Convert a relative path from the wire (`a/b/c.txt`) to what goes into a
/// `FILEDESCRIPTORW` (`a\b\c.txt`), dropping anything unsafe.
pub fn descriptor_name(rel: &str) -> Option<String> {
    let p = sharedesk_core::transfer::sanitize_rel_path(rel)?;
    let s = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\\");
    (s.encode_utf16().count() < 260).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_fragment() {
        let h = "Version:0.9\r\n<html><body><!--StartFragment--><b>hi</b><!--EndFragment--></body></html>";
        assert_eq!(html::fragment(h), "<b>hi</b>");
        assert_eq!(html::fragment("plain"), "plain");
    }

    #[test]
    fn descriptor_names() {
        assert_eq!(
            descriptor_name("Photos/2024/a.jpg").as_deref(),
            Some("Photos\\2024\\a.jpg")
        );
        assert_eq!(descriptor_name("../x"), None);
        assert_eq!(descriptor_name(&"a".repeat(300)), None);
    }
}
