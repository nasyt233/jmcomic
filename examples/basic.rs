//! Basic browsing example.
//!
//! Usage: `cargo run --example basic -- [album-id]`

use jmcomic::{JmClient, SearchQuery};

fn main() -> jmcomic::Result<()> {
    let client = JmClient::api()?;

    let page = client.search_with(&SearchQuery::new("test").page(1))?;
    println!("search: {} items, total {}", page.len(), page.total);
    for item in page.iter().take(5) {
        println!("  {}  {}", item.id, item.name);
    }

    let album = match std::env::args().nth(1) {
        Some(id) => client.album(id)?,
        None => match page.items.first() {
            Some(item) => client.album(&item.id)?,
            None => return Ok(()),
        },
    };
    println!(
        "\nalbum: {} ({} chapters, {} pages)",
        album.name,
        album.episodes.len(),
        album.page_count
    );

    if let Some(episode) = album.episodes.first() {
        let photo = client.photo(&episode.photo_id)?;
        println!(
            "chapter: {} ({} pages, scramble {:?})",
            photo.name,
            photo.len(),
            photo.scramble_id
        );
        if let Some(image) = photo.images().first() {
            let bytes = client.get_image(&image.download_url())?;
            println!(
                "first image: {} ({} bytes, {} strip(s) to decode)",
                image.filename(),
                bytes.len(),
                image.decode_num()
            );
        }
    }
    Ok(())
}
