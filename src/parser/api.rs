//! Parsers for the encrypted mobile API's JSON payloads.

use crate::entity::{AlbumDetail, Episode, PhotoDetail, RelatedAlbum, SearchItem, SearchPage};
use crate::error::{Error, Result};
use serde_json::Value;

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn field_str(obj: &Value, key: &str) -> String {
    obj.get(key).map(text).unwrap_or_default()
}

fn field_usize(obj: &Value, key: &str) -> usize {
    obj.get(key)
        .map(text)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
}

fn field_bool(obj: &Value, key: &str) -> bool {
    match obj.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "true" | "True"),
        _ => false,
    }
}

/// Read a string array. Also accepts a space-separated string (mobile API tags).
fn string_list(value: Option<&Value>, split_whitespace: bool) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(text)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => {
            let iter: Box<dyn Iterator<Item = &str>> = if split_whitespace {
                Box::new(s.split_whitespace())
            } else {
                Box::new(s.split(','))
            };
            iter.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Convert a Unix timestamp to `YYYY-MM-DD` without pulling in a date library.
fn timestamp_to_date(raw: &str) -> String {
    let Some(secs) = raw.parse::<i64>().ok() else {
        return String::new();
    };
    // Howard Hinnant's civil-from-days algorithm.
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Convert one album/search card into a [`SearchItem`].
pub(crate) fn parse_api_search_item(item: &Value) -> SearchItem {
    let category = item
        .get("category")
        .and_then(|c| c.get("title"))
        .map(text)
        .filter(|s| !s.is_empty());
    let sub_category = item
        .get("category_sub")
        .and_then(|c| c.get("title"))
        .map(text)
        .filter(|s| !s.is_empty());
    let update_at = item
        .get("update_at")
        .map(text)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok());
    let add_date = item.get("adddate").map(text).filter(|s| !s.is_empty());

    SearchItem {
        id: field_str(item, "id"),
        name: field_str(item, "name"),
        author: field_str(item, "author"),
        description: field_str(item, "description"),
        image: field_str(item, "image"),
        tags: Vec::new(),
        category,
        sub_category,
        update_at,
        add_date,
        liked: field_bool(item, "liked"),
        is_favorite: field_bool(item, "is_favorite"),
    }
}

fn items_to_page(items: &[Value], total: usize, page: u32, page_size: usize) -> SearchPage {
    SearchPage {
        items: items.iter().map(parse_api_search_item).collect(),
        total,
        page,
        page_size,
    }
}

/// Parse `/search` (object with `content` and `total`).
pub(crate) fn parse_api_search(value: &Value, page: u32) -> Result<SearchPage> {
    let items = value
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Parse("search response has no content array".into()))?;
    let total = field_usize(value, "total");
    Ok(items_to_page(items, total, page, 80))
}

/// Parse endpoints that return a bare array of cards (`/latest`, `/random_recommend`).
pub(crate) fn parse_api_list(value: &Value, page: u32) -> Result<SearchPage> {
    let items = value
        .as_array()
        .ok_or_else(|| Error::Parse("expected an array of albums".into()))?;
    Ok(items_to_page(items, items.len(), page, 80.max(items.len())))
}

/// Parse an album payload into [`AlbumDetail`].
pub(crate) fn parse_api_album(value: &Value) -> Result<AlbumDetail> {
    if !value.is_object() || value.get("name").is_none() {
        return Err(Error::NotFound("album".into()));
    }

    let album_id = field_str(value, "id");
    let name = field_str(value, "name");
    let mut episodes: Vec<Episode> = value
        .get("series")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| Episode {
                    photo_id: field_str(item, "id"),
                    index: field_str(item, "sort")
                        .parse::<u32>()
                        .or_else(|_| field_str(item, "sort").parse::<f64>().map(|f| f as u32))
                        .unwrap_or(0),
                    title: field_str(item, "name"),
                })
                .filter(|e| !e.photo_id.is_empty())
                .collect()
        })
        .unwrap_or_default();

    episodes.sort_by_key(|e| e.index);
    episodes.dedup_by_key(|e| e.index);
    if episodes.is_empty() {
        episodes.push(Episode {
            photo_id: album_id.clone(),
            index: 1,
            title: name.clone(),
        });
    }

    let related = value
        .get("related_list")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| RelatedAlbum {
                    album_id: field_str(item, "id"),
                    name: field_str(item, "name"),
                    author: field_str(item, "author"),
                    image: field_str(item, "image"),
                })
                .filter(|r| !r.album_id.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Ok(AlbumDetail {
        album_id,
        series_id: field_str(value, "series_id"),
        scramble_id: field_str(value, "scramble_id"),
        name,
        description: field_str(value, "description"),
        page_count: field_usize(value, "total_photos"),
        pub_date: timestamp_to_date(&field_str(value, "addtime")),
        update_date: timestamp_to_date(&field_str(value, "update_date")),
        likes: field_str(value, "likes"),
        views: field_str(value, "total_views"),
        comment_count: field_usize(value, "comment_total"),
        works: string_list(value.get("works"), false),
        actors: string_list(value.get("actors"), false),
        tags: string_list(value.get("tags"), false),
        authors: string_list(value.get("author"), false),
        related,
        is_favorite: field_bool(value, "is_favorite"),
        liked: field_bool(value, "liked"),
        episodes,
    })
}

/// Parse a chapter payload into [`PhotoDetail`].
pub(crate) fn parse_api_photo(value: &Value) -> Result<PhotoDetail> {
    if !value.is_object() || value.get("name").is_none() {
        return Err(Error::NotFound("chapter".into()));
    }

    let photo_id = field_str(value, "id");
    let pages = value
        .get("images")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(text).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    let sort = value
        .get("series")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().find_map(|item| {
                let id = field_str(item, "id");
                if id == photo_id {
                    field_str(item, "sort").parse::<u32>().ok()
                } else {
                    None
                }
            })
        })
        .unwrap_or(1);

    Ok(PhotoDetail {
        photo_id,
        name: field_str(value, "name"),
        series_id: field_str(value, "series_id"),
        sort,
        tags: string_list(value.get("tags"), true),
        scramble_id: None,
        pages,
        image_domain: None,
        author: value.get("author").map(text).filter(|s| !s.is_empty()),
        from_album: None,
        query_params: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timestamp_dates_are_formatted() {
        assert_eq!(timestamp_to_date("1793602446"), "2026-11-02");
        assert_eq!(timestamp_to_date("0"), "1970-01-01");
        assert_eq!(timestamp_to_date("not-a-number"), "");
    }

    #[test]
    fn parses_search() {
        let value = json!({
            "total": "48",
            "content": [{
                "id": "1487787",
                "author": "author",
                "name": "name",
                "description": null,
                "image": "",
                "category": {"id": "1", "title": "同人"},
                "category_sub": {"id": "3", "title": "短篇"},
                "update_at": 1793606324,
                "adddate": "2026-11-02",
                "liked": false,
                "is_favorite": false
            }]
        });
        let page = parse_api_search(&value, 1).unwrap();
        assert_eq!(page.total, 48);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "name");
        assert_eq!(page.items[0].category.as_deref(), Some("同人"));
        assert_eq!(page.items[0].update_at, Some(1_793_606_324));
    }

    #[test]
    fn parses_album_and_makes_single_episode() {
        let value = json!({
            "id": 42,
            "name": "Album",
            "tags": ["tag1", "tag2"],
            "author": ["Alice"],
            "total_photos": "12",
            "addtime": "1793602446",
            "series": [],
            "series_id": "0",
            "comment_total": "3",
            "likes": "9",
            "total_views": "100",
            "description": "desc",
            "works": [],
            "actors": [],
            "related_list": [],
            "liked": false,
            "is_favorite": true
        });
        let album = parse_api_album(&value).unwrap();
        assert_eq!(album.album_id, "42");
        assert_eq!(album.page_count, 12);
        assert_eq!(album.episodes.len(), 1);
        assert_eq!(album.episodes[0].photo_id, "42");
        assert_eq!(album.tags, vec!["tag1", "tag2"]);
        assert!(album.is_favorite);
    }

    #[test]
    fn parses_chapter() {
        let value = json!({
            "id": 7,
            "name": "Chapter 1",
            "tags": "a b c",
            "series_id": "0",
            "images": ["00001.jpg", "00002.jpg"],
            "series": []
        });
        let photo = parse_api_photo(&value).unwrap();
        assert_eq!(photo.pages.len(), 2);
        assert_eq!(photo.tags, vec!["a", "b", "c"]);
        assert!(photo.is_single_album());
    }
}
