//! @file `lib.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `BeaudyShell` GPU cockpit UI, layout engine, and `AccessKit` tree.
//!
//! @since 13/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]

// ---------- IMPORTS
pub mod a11y;
pub mod app;
pub mod atlas;
pub mod error;
pub mod layout;
pub mod renderer;
pub mod shaders;
pub mod state;
pub mod theme;

// ---------- RE-EXPORTS
pub use a11y::{A11yTreeBuilder, AnnouncementThrottle};
pub use app::run_desktop;
pub use error::UiError;
pub use layout::{BlockLayout, CockpitLayout, PromptLayout, RectPx, compute_layout};
pub use state::{ArgumentLensState, CockpitAction, CockpitState};
pub use theme::ColorRgba;
