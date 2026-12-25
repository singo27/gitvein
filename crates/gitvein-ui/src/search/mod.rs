//! VS Code-style workspace content search panel (`Ctrl+Shift+F` / `⌘⇧F`),
//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P` / `⌘P`), and
//! declarative Command Palette modal (`Ctrl+Shift+P` / `⌘⇧P`).

mod command_palette;
mod content_search;
mod quick_open;

pub use command_palette::{
    CommandCategory, CommandContextFlags, CommandDescriptor, CommandId, CommandMatch,
    CommandPaletteEvent, CommandPaletteModal,
};
pub use content_search::{
    flatten_search_rows, ContentSearchEvent, ContentSearchView, FlatSearchRow,
    SearchContextMenuBuilder, SearchContextMenuRequest, SearchOpenFileHistoryRequest,
    SearchOpenInOtherSplitRequest, SearchToastRequest,
};
pub use quick_open::{QuickOpenEvent, QuickOpenModal};
