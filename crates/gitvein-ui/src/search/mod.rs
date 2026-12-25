//! VS Code-style workspace content search panel (`Ctrl+Shift+F` / `⌘⇧F`) and
//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P` / `⌘P`).

mod content_search;
mod quick_open;

pub use content_search::{
    flatten_search_rows, ContentSearchEvent, ContentSearchView, FlatSearchRow,
    SearchContextMenuBuilder, SearchContextMenuRequest, SearchOpenFileHistoryRequest,
    SearchOpenInOtherSplitRequest, SearchToastRequest,
};
pub use quick_open::{QuickOpenEvent, QuickOpenModal};
