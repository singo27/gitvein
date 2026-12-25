//! VS Code-style workspace content search panel (`Ctrl+Shift+F` / `⌘⇧F`),
//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P` / `⌘P`), and
//! declarative Command Palette modal (`Ctrl+Shift+P` / `⌘⇧P`).

mod command_palette;
mod content_search;
mod quick_open;

pub use command_palette::{
    compute_highlight_ranges, filter_commands, first_enabled_index, resolve_selected_command,
    step_selection, CommandCategory, CommandContextFlags, CommandDescriptor, CommandId,
    CommandMatch, CommandPaletteEvent, CommandPaletteModal,
};
pub use content_search::{
    flatten_search_rows, ContentSearchEvent, ContentSearchView, FlatSearchRow,
    SearchContextMenuBuilder, SearchContextMenuRequest, SearchOpenFileHistoryRequest,
    SearchOpenInOtherSplitRequest, SearchToastRequest,
};
pub use quick_open::{QuickOpenEvent, QuickOpenModal};
