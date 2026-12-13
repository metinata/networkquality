//! networkquality measures how responsive an internet connection stays
//! under load (draft-ietf-ippm-responsiveness), finds where the delay
//! builds up, and explains how to fix it.
//!
//! The binary is a thin layer over this library: [`measure::run`] runs a
//! test, [`diag::analyze`] diagnoses it, [`advice::advise`] turns the
//! diagnosis into steps, and [`report`] prints it all.

pub mod advice;
pub mod cli;
pub mod config;
pub mod diag;
pub mod error;
pub mod history;
pub mod measure;
pub mod net;
pub mod report;
pub mod server;
pub mod stats;
pub mod sysinfo;
pub mod term;
