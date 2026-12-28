mod address_bar;
mod browser;
mod commands;
mod context_menu;
mod display;
mod file_drag;
mod file_list;
mod folder_sizes;
mod folder_views;
mod icons;
mod list_input;
mod marks;
mod operations;
mod photos;
mod preview;
mod search;
mod session;
mod settings;
mod sidebar;
mod tab;
mod tab_strip;
mod theme;
#[cfg(windows)]
mod title_bar;
mod tool_window;
mod tree;
mod watch;
mod window;

pub use icons::XfmAssets;
#[cfg(windows)]
pub use session::ExitWrites;
pub use session::{WindowSession, window_bounds};
#[cfg(target_os = "macos")]
pub use window::register_open_urls;
pub use window::{init, new_root, reopen};

#[cfg(windows)]
pub use title_bar::native_handle;

mod inspector;
