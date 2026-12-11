//! Opt-in development-only dynamic library isolating the `windows` crate so
//! `harbor-dev-dylib` stays below the Windows PE 65,535 exported-symbol limit.
#![allow(unused_extern_crates)]

#[cfg(windows)]
extern crate windows;
