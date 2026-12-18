//! @file `lib.rs`
//!
//! @version 0.2.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `BeaudyShell` GPU cockpit UI, layout engine, and `AccessKit` tree.
//!
//! @since 13/12/2026
//! @updated 18/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

// ---------- IMPORTS
pub mod a11y;
pub mod app;
pub mod atlas;
pub mod config;
pub mod error;
pub mod input;
pub mod layout;
pub mod renderer;
pub mod shaders;
pub mod state;
pub mod text;
pub mod theme;
pub mod updater;

// ---------- RE-EXPORTS
pub use a11y::{A11yTreeBuilder, AnnouncementThrottle};
pub use app::run_desktop;
pub use config::{BeaudyConfig, CONFIG_FILE_NAME};
pub use error::UiError;
pub use layout::{BlockLayout, CockpitLayout, PromptLayout, RectPx, TopBarLayout, compute_layout};
pub use state::{ArgumentLensState, CockpitAction, CockpitState, PendingDispatch};
pub use theme::ColorRgba;
pub use updater::{UpdateStatus, Updater, run_apply_update, run_check_update};
