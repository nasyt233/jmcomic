//! Data models returned by the client.

use crate::crypto::scramble_num;
use serde::Serialize;

/// One chapter inside an album.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Episode {
    /// Chapter ("photo") id.
    pub photo_id: String,
    /// 1-based chapter number.
    pub index: u32,
    /// Chapter title.
    pub title: String,
}

/// A related album shown in the "related comics" block.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct RelatedAlbum {
    pub album_id: String,
    pub name: String,
    pub author: String,
    pub image: String,
}

/// Album (series/book) detail.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct AlbumDetail {
    /// Album id.
    pub album_id: String,
    /// Series id; `"0"` for a single-chapter work.
    pub series_id: String,
    /// Scramble threshold (used for image decoding).
    pub scramble_id: String,
    /// Album title.
    pub name: String,
    /// Description (may be empty).
    pub description: String,
    /// Total number of pages/photos reported by the site.
    pub page_count: usize,
    /// Publication date (`YYYY-MM-DD` when available).
    pub pub_date: String,
    /// Last update date (`YYYY-MM-DD` when available).
    pub update_date: String,
    /// Likes count as a display string, e.g. `"590"`.
    pub likes: String,
    /// Views count as a display string, e.g. `"10K"`.
    pub views: String,
    /// Comment count.
    pub comment_count: usize,
    /// Works / franchises.
    pub works: Vec<String>,
    /// Characters / actors.
    pub actors: Vec<String>,
    /// Tags.
    pub tags: Vec<String>,
    /// Authors. The first one is returned by [`AlbumDetail::author`].
    pub authors: Vec<String>,
    /// Related albums.
    pub related: Vec<RelatedAlbum>,
    /// Whether the current session has favorited this album.
    pub is_favorite: bool,
    /// Whether the current session has liked this album.
    pub liked: bool,
    /// Chapters in reading order. A single-chapter album gets one synthetic episode.
    pub episodes: Vec<Episode>,
}

impl AlbumDetail {
    /// First author, or `"default_author"` when the site reports none.
    pub fn author(&self) -> &str {
        self.authors
            .first()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("default_author")
    }

    /// Alias for the album title.
    pub fn title(&self) -> &str {
        &self.name
    }

    /// Build a chapter stub from one of the episodes.
    pub fn photo_stub(&self, index: usize) -> Option<PhotoDetail> {
        let episode = self.episodes.get(index)?;
        Some(PhotoDetail {
            photo_id: episode.photo_id.clone(),
            name: episode.title.clone(),
            series_id: if self.series_id == "0" || self.series_id.is_empty() {
                self.album_id.clone()
            } else {
                self.series_id.clone()
            },
            sort: episode.index,
            tags: self.tags.clone(),
            scramble_id: Some(self.scramble_id.clone()),
            pages: Vec::new(),
            image_domain: None,
            author: Some(self.author().to_string()),
            from_album: Some(Box::new(self.clone())),
            query_params: None,
        })
    }
}

/// Chapter ("photo") detail, including the page filename list.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct PhotoDetail {
    /// Chapter/photo id.
    pub photo_id: String,
    /// Chapter title.
    pub name: String,
    /// Parent album id (`"0"` means this chapter is a single work).
    pub series_id: String,
    /// Raw sort value reported by the site.
    pub sort: u32,
    /// Tags (from the album when available, otherwise parsed from the chapter).
    pub tags: Vec<String>,
    /// Scramble threshold. `None` if it has not been fetched yet.
    pub scramble_id: Option<String>,
    /// Image file names, e.g. `"00001.webp"`.
    pub pages: Vec<String>,
    /// Image host (with scheme), e.g. `"https://cdn-msp.example.com"`.
    pub image_domain: Option<String>,
    /// Author fallback for chapters fetched without their album.
    pub author: Option<String>,
    /// Parent album, when fetched.
    pub from_album: Option<Box<AlbumDetail>>,
    /// Query string found on an image URL (`v=...`, `pc=...`), if any.
    pub query_params: Option<String>,
}

impl PhotoDetail {
    /// Parent album id. Single works use their own photo id.
    pub fn album_id(&self) -> String {
        if self.is_single_album() {
            self.photo_id.clone()
        } else {
            self.series_id.clone()
        }
    }

    /// Whether this chapter is a standalone work.
    pub fn is_single_album(&self) -> bool {
        self.series_id.is_empty() || self.series_id == "0"
    }

    /// Display number of this chapter (1-based).
    pub fn display_index(&self) -> u32 {
        let sort = if self.sort == 0 { 1 } else { self.sort };
        if self.is_single_album() && self.sort == 2 {
            1
        } else {
            sort
        }
    }

    /// Author name, preferring the parent album.
    pub fn author(&self) -> &str {
        if let Some(album) = &self.from_album {
            return album.author();
        }
        self.author
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("default_author")
    }

    /// Alias for the chapter title.
    pub fn title(&self) -> &str {
        &self.name
    }

    /// Number of pages.
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    /// Whether the chapter has no pages.
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Build download descriptors for every page.
    ///
    /// Requires that an image domain was resolved by the client.
    pub fn images(&self) -> Vec<ImageDetail> {
        let domain = self
            .image_domain
            .as_deref()
            .unwrap_or("https://cdn-msp.jmdanjonproxy.vip");
        let scramble_id = self.scramble_id.as_deref().unwrap_or("0");
        self.pages
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let url = format!("{domain}/media/photos/{}/{}", self.photo_id, name);
                ImageDetail::new(
                    &self.photo_id,
                    scramble_id,
                    &url,
                    name,
                    i + 1,
                    self.query_params.as_deref(),
                )
            })
            .collect()
    }
}

/// One downloadable page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ImageDetail {
    /// Photo/chapter id (also the `aid` used by the scramble algorithm).
    pub aid: String,
    /// Scramble threshold.
    pub scramble_id: String,
    /// Image URL without query parameters.
    pub url: String,
    /// File name without extension, e.g. `"00001"`.
    pub file_name: String,
    /// Extension including the dot, e.g. `".webp"`.
    pub suffix: String,
    /// 1-based page number.
    pub index: usize,
    /// Optional query string (without `?`).
    pub query_params: Option<String>,
}

impl ImageDetail {
    /// Construct from a full URL and file name.
    pub fn new(
        aid: &str,
        scramble_id: &str,
        url: &str,
        file_name_with_suffix: &str,
        index: usize,
        query_params: Option<&str>,
    ) -> Self {
        let (file_name, suffix) = split_suffix(file_name_with_suffix);
        Self {
            aid: aid.to_string(),
            scramble_id: scramble_id.to_string(),
            url: url.to_string(),
            file_name,
            suffix,
            index,
            query_params: query_params.map(str::to_string),
        }
    }

    /// File name including extension.
    pub fn filename(&self) -> String {
        format!("{}{}", self.file_name, self.suffix)
    }

    /// URL actually requested (including `?query` when present).
    pub fn download_url(&self) -> String {
        match &self.query_params {
            Some(q) if !q.is_empty() => format!("{}?{}", self.url, q),
            _ => self.url.clone(),
        }
    }

    /// Whether the page is animated GIF (never scrambled).
    pub fn is_gif(&self) -> bool {
        self.suffix.eq_ignore_ascii_case(".gif")
    }

    /// Number of strips to reorder; `0` means the bytes are already plain.
    ///
    /// JMComic computes the MD5-derived strip count from the page file name
    /// **without** its extension (e.g. `00001`, not `00001.webp`).
    pub fn decode_num(&self) -> u32 {
        if self.is_gif() {
            return 0;
        }
        let scramble_id = self.scramble_id.parse::<u64>().unwrap_or(0);
        let aid = self.aid.parse::<u64>().unwrap_or(0);
        scramble_num(scramble_id, aid, &self.file_name)
    }
}

fn split_suffix(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (name[..pos].to_string(), name[pos..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

/// One search/category/latest result card.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct SearchItem {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub image: String,
    /// Tags shown on the result card when available.
    pub tags: Vec<String>,
    /// Main category title, e.g. `"同人"`.
    pub category: Option<String>,
    /// Sub-category title, e.g. `"短篇"`.
    pub sub_category: Option<String>,
    /// Unix timestamp of the last update.
    pub update_at: Option<i64>,
    /// Publication date string (`YYYY-MM-DD`) when the API provides it.
    pub add_date: Option<String>,
    pub liked: bool,
    pub is_favorite: bool,
}

/// A page of search/category/latest results.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct SearchPage {
    pub items: Vec<SearchItem>,
    /// Total number of matching albums reported by the site.
    pub total: usize,
    /// Current 1-based page.
    pub page: u32,
    /// Assumed page size.
    pub page_size: usize,
}

impl SearchPage {
    /// Number of items on this page.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether this page has no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Iterate over result items.
    pub fn iter(&self) -> std::slice::Iter<'_, SearchItem> {
        self.items.iter()
    }

    /// Total page count derived from `total` and `page_size`.
    pub fn page_count(&self) -> usize {
        if self.total == 0 || self.page_size == 0 {
            0
        } else {
            self.total.div_ceil(self.page_size)
        }
    }

    /// Wrap a single album (used when searching an exact JM id redirects to an album page).
    pub fn from_single_album(album: &AlbumDetail, page: u32) -> Self {
        Self {
            items: vec![SearchItem {
                id: album.album_id.clone(),
                name: album.name.clone(),
                author: album.author().to_string(),
                description: String::new(),
                image: String::new(),
                tags: Vec::new(),
                category: None,
                sub_category: None,
                update_at: None,
                add_date: None,
                liked: album.liked,
                is_favorite: album.is_favorite,
            }],
            total: 1,
            page,
            page_size: 80,
        }
    }
}
