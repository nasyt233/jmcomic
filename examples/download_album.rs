//! Download an album.
//!
//! Usage: `cargo run --example download_album -- <album-id> [output-dir]`

use jmcomic::{DownloadOptions, JmClient};

fn main() -> jmcomic::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(album_id) = args.next() else {
        eprintln!("usage: download_album <album-id> [output-dir]");
        std::process::exit(2);
    };
    let output = args.next().unwrap_or_else(|| "./downloads".to_string());

    let client = JmClient::api()?;
    let options = DownloadOptions::new(output);
    let report = client.download_album(album_id, &options)?;

    println!(
        "saved {} image(s), {} failure(s)",
        report.files.len(),
        report.failures.len()
    );
    for failure in &report.failures {
        eprintln!(
            "[{}] {}: {}",
            failure.index, failure.file_name, failure.error
        );
    }
    Ok(())
}
