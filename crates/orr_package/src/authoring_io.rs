//! Directory-pinned primitives shared by offline authoring callers.
//! Callers own path policy and must pass already validated absolute directory paths.
//! Trusted stable ancestry is required; this module does not establish a sandbox.

pub(crate) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(target_os = "linux")]
pub(crate) use linux::*;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(windows)]
mod windows;
