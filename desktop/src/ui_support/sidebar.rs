pub(crate) mod commands;
use crate::session_list::Filter;
use meerkat_presentation::language::Locale;
pub(crate) fn filter_label(filter: Filter, locale: Locale) -> &'static str {
    match filter {
        Filter::All => locale.text("All", "全部"),
        Filter::NeedsInput => locale.text("Needs input", "需要输入"),
        Filter::ToReview => locale.text("To review", "待审阅"),
        Filter::Running => locale.text("Running", "运行中"),
        Filter::Done => locale.text("Done", "已完成"),
        Filter::Archived => locale.text("Archived", "已归档"),
    }
}
