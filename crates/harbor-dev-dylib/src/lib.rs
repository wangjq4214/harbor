//! Opt-in development-only dynamic library bundling shared heavy GPU/window
//! dependencies (`wgpu`, `winit`) while importing `windows` from
//! `harbor-dev-windows-dylib` to stay within the Windows PE symbol limit.
#![allow(unused_extern_crates)]

extern crate harbor_dev_windows_dylib;
extern crate tracing_subscriber;
extern crate wgpu;
extern crate winit;
