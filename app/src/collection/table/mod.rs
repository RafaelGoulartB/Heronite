use gpui_kit::SharedString;
use heronite_data::table::Column;

use super::CollectionView;

impl CollectionView {
    pub(super) fn active_column_sort(&self) -> Option<&Column> {
        self.ui.column_sort.as_ref().filter(|c| self.lib.as_ref().is_some_and(|l| c.available(&l.custom_fields)))
    }

    pub(super) fn column_label(&self, field: &Column) -> SharedString {
        let fields = self.lib.as_ref().map_or(&[][..], |l| l.custom_fields.fields.as_slice());
        SharedString::from(field.label(fields).to_owned())
    }
}
