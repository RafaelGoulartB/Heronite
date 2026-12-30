//! Size, free space and warnings shared by all built-in store install dialogs.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::disk::DiskSpace;
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;

use crate::console::list::Row;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::error_box;
use crate::ui::icon;

#[derive(Default)]
pub(super) struct InstallSizes {
    /// (Download, installed) bytes of the current selection.
    pub bytes: Option<(u64, u64)>,
    pub estimated_download: bool,
    pub error: Option<String>,
    pub space: Option<DiskSpace>,
    pub reserved: u64,
}

impl InstallSizes {
    fn download_text(&self, bytes: u64) -> String {
        let size = file_size_local(bytes as f64);
        if self.estimated_download {
            format!("≈ {size}")
        } else {
            size
        }
    }

    fn after_install(&self) -> Option<i128> {
        let free = self.space.as_ref()?.free.saturating_sub(self.reserved);
        let (_, disk) = self.bytes?;
        Some(i128::from(free) - i128::from(disk))
    }

    pub(super) fn not_enough(&self) -> bool {
        self.after_install().is_some_and(|bytes| bytes < 0)
    }

    pub(super) fn row(&self) -> Div {
        let cell = |ic: Icon, label: &str, value: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(ic, px(16.), theme::text_primary()))
                .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(format!("{label}:")))
                .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(value))
        };
        let mut row = div().flex().flex_wrap().gap_x(px(28.)).gap_y(px(6.));
        if let Some((download, disk)) = self.bytes {
            row = row.child(cell(Icon::Download, tr!("Download size"), self.download_text(download))).child(cell(
                Icon::FaHardDrive,
                tr!("Install size"),
                file_size_local(disk as f64),
            ));
        } else if let Some(err) = &self.error {
            row = row.child(error_box(err.lines().next().unwrap_or("").to_string()));
        } else {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::FaSpinner, px(16.), theme::text_primary()))
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Getting download and install size..."))),
            );
        }
        row
    }

    pub(super) fn space_line(&self) -> Option<Div> {
        let space = self.space.as_ref()?;
        let mut line = div()
            .text_size(px(13.))
            .text_color(theme::text_muted())
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(tr!("Space available: {space}", space = space.message));
        if self.reserved > 0 {
            line = line.child(tr!("({size} for the download queue)", size = file_size_local(self.reserved as f64)));
        }
        if let Some(after) = self.after_install().filter(|n| *n >= 0) {
            line = line.child(tr!(" - After install: {size}", size = file_size_local(after as f64)));
        }
        if !space.writable {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("Warning: path might not be writable.")));
        }
        if self.not_enough() {
            line = line.child(div().text_color(theme::caution_text()).child(tr!("(Not enough disk space)")));
        }
        Some(line)
    }

    pub(super) fn console_row(&self) -> Row {
        let sizes = match (self.bytes, &self.error) {
            (Some((download, disk)), _) => tr!(
                "Download {download}  \u{b7}  On disk {disk}",
                download = self.download_text(download),
                disk = file_size_local(disk as f64)
            ),
            (None, Some(e)) => tr!("Could not read the sizes: {error}", error = e.lines().next().unwrap_or("")),
            (None, None) => tr!("Getting the download and install size\u{2026}").into(),
        };
        Row::info("sizes", tr!("Size"), sizes).icon(Icon::FaHardDrive)
    }

    pub(super) fn path_row(&self, path: String) -> Row {
        let mut note = match &self.space {
            Some(s) if s.writable => tr!("Free space: {space}", space = s.message),
            Some(s) => tr!("Free space: {space} (may not be writable)", space = s.message),
            None => String::new(),
        };
        if self.not_enough() {
            note.push(' ');
            note.push_str(tr!("(Not enough disk space)"));
        }
        Row::text("path", tr!("Install folder"), path).icon(Icon::FolderOpen).desc(note)
    }
}

#[cfg(test)]
mod tests {
    use super::{DiskSpace, InstallSizes};

    #[test]
    fn a_warning_requires_a_known_install_size_and_includes_queued_files() {
        let mut sizes = InstallSizes {
            space: Some(DiskSpace { free: 100, total: 200, writable: true, message: String::new() }),
            reserved: 20,
            ..Default::default()
        };
        assert_eq!(sizes.after_install(), None);
        assert!(!sizes.not_enough());
        sizes.bytes = Some((50, 80));
        assert_eq!(sizes.after_install(), Some(0));
        assert!(!sizes.not_enough());
        sizes.bytes = Some((50, 81));
        assert!(sizes.not_enough());
        sizes.bytes = None;
        assert!(!sizes.not_enough());
    }
}
