//! Ferrite — a native, isolated Minecraft launcher.
//!
//! Library core: profiles, Mojang version management, authentication,
//! Java runtimes, mod loaders, launch pipeline. The UI lives in `main.rs`.

pub mod auth;
pub mod error;
pub mod launch;
pub mod mojang;
pub mod msauth;
pub mod profile;
pub mod runtime;

pub use error::{Error, Result};
