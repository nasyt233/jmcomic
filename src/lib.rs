//! # jmcomic
//!
//! A Rust client library for JMComic. It mirrors the core of the Python
//! [`jmcomic`](https://pypi.org/project/jmcomic/) package:
//!
//! - mobile encrypted API with host rotation and image CDN fallback;
//! - search, tag search, category browsing and latest updates;
//! - daily/weekly/monthly/all-time hot rankings, random albums, related
//!   albums and hot tags;
//! - album and chapter detail parsing;
//! - image download with strip unscrambling and CDN fallback;
//! - album/chapter download with configurable directory templates;
//! - ZIP/PDF packaging with optional passwords.
//!
//! Returned models implement [`serde::Serialize`], so they can be written as
//! JSON directly. Client initialization is lazy and network failures are
//! retried rather than making `JmClient::new` fail at startup.
//!
//! The crate also ships a `jmcomic` binary (see the README for CLI usage).
//!
//! ## Quick start
//!
//! ```no_run
//! use jmcomic::{DownloadOptions, JmClient};
//!
//! fn main() -> jmcomic::Result<()> {
//!     let client = JmClient::api()?;
//!
//!     let page = client.search("keyword", 1)?;
//!     for item in page.iter() {
//!         println!("{} {}", item.id, item.name);
//!     }
//!
//!     let album = client.album("500000")?;
//!     println!("{} ({} chapters)", album.name, album.episodes.len());
//!
//!     let options = DownloadOptions::default();
//!     let report = client.download_album_detail(&album, &options)?;
//!     println!("saved {} images, {} failed", report.files.len(), report.failures.len());
//!     Ok(())
//! }
//! ```
//!
//! The client is blocking and cheap to clone, so it can be shared between
//! threads or wrapped in `spawn_blocking` from an async runtime.
//!
//! ## Scope
//!
//! This crate focuses on anonymous search and downloads. Login, favorites,
//! comments, tracking and other account-bound features are not implemented.

#![forbid(unsafe_code)]

mod client;
pub mod config;
pub mod crypto;
mod download;
pub mod entity;
pub mod error;
pub mod id;
mod pack;
mod parser;
mod query;

pub use client::JmClient;
pub use config::{category, order, time_range, JmOption, RankPeriod};
pub use download::{
    decode_image_bytes, DirRule, DownloadFailure, DownloadOptions, DownloadProgress, DownloadReport,
};
pub use entity::{
    AlbumDetail, Episode, ImageDetail, PhotoDetail, RelatedAlbum, SearchItem, SearchPage,
};
pub use error::{Error, Result};
pub use id::parse_id;
pub use pack::{pack_files, pack_paths, PackFormat, PackReport};
pub use query::SearchQuery;
