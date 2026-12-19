//! Opt-in live smoke test. Run with:
//!
//! ```bash
//! cargo test --test live -- --ignored --nocapture
//! ```

use jmcomic::{JmClient, SearchQuery};

#[test]
#[ignore = "requires network access to JMComic"]
fn live_api_smoke() -> jmcomic::Result<()> {
    let client = JmClient::api()?;
    let page = client.search_with(&SearchQuery::new("test").page(1))?;
    assert!(!page.items.is_empty());

    let first = &page.items[0];
    let album = client.album(&first.id)?;
    assert!(!album.name.is_empty());
    assert!(!album.episodes.is_empty());

    let photo = client.photo(&album.episodes[0].photo_id)?;
    assert!(!photo.pages.is_empty());
    assert!(photo.scramble_id.is_some());

    let image = &photo.images()[0];
    let bytes = client.get_image(&image.download_url())?;
    assert!(!bytes.is_empty());
    Ok(())
}
