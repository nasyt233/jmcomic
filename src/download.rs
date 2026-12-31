//! Album/chapter download helpers with a small path-template language.

use crate::client::JmClient;
use crate::entity::{AlbumDetail, ImageDetail, PhotoDetail};
use crate::error::{Error, Result};
use image::{DynamicImage, GenericImageView, RgbImage};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where and how downloaded images are stored.
///
/// Paths are templates. Available placeholders:
///
/// Common: `album_id`, `series_id`, `album_name`, `title`, `author`, `tags`,
/// `photo_id`, `photo_name`, `index`, `sort`, `page_count`.
///
/// Example:
/// ```
/// use jmcomic::DirRule;
///
/// let rule = DirRule::new("./downloads")
///     .with_album_path("{album_name}")
///     .with_photo_path("{index:03} {photo_name}");
/// assert_eq!(rule.base_dir.to_string_lossy(), "./downloads");
/// ```
#[derive(Debug, Clone)]
pub struct DirRule {
    /// Base directory. Relative paths are resolved against the process CWD.
    pub base_dir: PathBuf,
    /// Directory below `base_dir` for an album (may be empty).
    pub album_path: String,
    /// Directory below the album directory for a chapter (may be empty).
    pub photo_path: String,
}

impl DirRule {
    /// `base_dir / album_name`. Images go directly inside the album folder.
    ///
    /// Multi-chapter albums get a `001_` style prefix on page file names to
    /// avoid collisions when chapters share this folder.
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
            album_path: "{album_name}".to_string(),
            photo_path: String::new(),
        }
    }

    /// Set the album directory template.
    pub fn with_album_path(mut self, template: impl Into<String>) -> Self {
        self.album_path = template.into();
        self
    }

    /// Set the chapter directory template.
    pub fn with_photo_path(mut self, template: impl Into<String>) -> Self {
        self.photo_path = template.into();
        self
    }

    /// Put every chapter directly under `base_dir` (no album directory).
    ///
    /// Useful for a single-chapter download: `base_dir / photo_name`.
    pub fn flat(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
            album_path: String::new(),
            photo_path: "{photo_name}".to_string(),
        }
    }

    fn resolve(&self, album: Option<&AlbumDetail>, photo: &PhotoDetail) -> Result<PathBuf> {
        let context = template_context(album, photo);
        let mut path = self.base_dir.clone();
        for template in [&self.album_path, &self.photo_path] {
            if template.trim().is_empty() {
                continue;
            }
            let rendered = render_template(template, &context)?;
            for segment in rendered.split('/') {
                let segment = sanitize_component(segment);
                if segment.is_empty() {
                    continue;
                }
                path.push(segment);
            }
        }
        Ok(path)
    }
}

/// Download options (directory rule + image decoding behaviour).
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub dir_rule: DirRule,
    /// Decode strip-scrambled images before saving. Defaults to `true`.
    pub decode: bool,
    /// Overwrite files that already exist. Defaults to `false` (skip existing).
    pub overwrite: bool,
    /// Number of parallel image downloads per chapter (1-64). Defaults to 16.
    pub image_threads: usize,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            dir_rule: DirRule::new("."),
            decode: true,
            overwrite: false,
            image_threads: 16,
        }
    }
}

impl DownloadOptions {
    /// Create options with the default `base_dir/{album_name}` rule.
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir_rule: DirRule::new(base_dir),
            ..Self::default()
        }
    }

    /// Enable or disable image unscrambling.
    pub fn decode(mut self, decode: bool) -> Self {
        self.decode = decode;
        self
    }

    /// Overwrite existing files instead of skipping them.
    pub fn overwrite(mut self, overwrite: bool) -> Self {
        self.overwrite = overwrite;
        self
    }

    /// Set parallel image download count (clamped to 1-64 when used).
    pub fn image_threads(mut self, threads: usize) -> Self {
        self.image_threads = threads;
        self
    }

    /// Replace the directory rule.
    pub fn dir_rule(mut self, rule: DirRule) -> Self {
        self.dir_rule = rule;
        self
    }
}

/// A failed image inside a downloaded chapter, or a chapter whose metadata could not be fetched.
#[derive(Debug, Clone)]
pub struct DownloadFailure {
    /// 1-based page number.
    pub index: usize,
    pub file_name: String,
    pub error: String,
}

/// Result of downloading one chapter.
#[derive(Debug, Clone, Default)]
pub struct DownloadReport {
    /// Files that were written (or already existed when `overwrite == false`).
    pub files: Vec<PathBuf>,
    /// Files that already existed and were skipped.
    pub skipped: usize,
    /// Images that failed; other images are still downloaded.
    pub failures: Vec<DownloadFailure>,
}

impl DownloadReport {
    /// Whether every requested image is available.
    pub fn is_complete(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Snapshot passed to download progress callbacks.
///
/// `bytes` counts bytes actually downloaded for the current chapter during
/// this call (already existing files contribute 0). `elapsed` is the time
/// since the first page of the chapter started.
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub photo_id: String,
    pub photo_name: String,
    /// 1-based chapter number within the album (1 for single-chapter calls).
    pub chapter_index: usize,
    pub chapter_total: usize,
    /// Pages finished so far (successful + failed).
    pub completed: usize,
    pub total: usize,
    pub failed: usize,
    pub bytes: u64,
    pub elapsed: Duration,
}

impl DownloadProgress {
    /// Percentage in `0.0..=100.0`.
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            self.completed as f64 * 100.0 / self.total as f64
        }
    }

    /// Average download speed in bytes/second.
    pub fn speed_bps(&self) -> f64 {
        let seconds = self.elapsed.as_secs_f64();
        if seconds < 0.05 {
            0.0
        } else {
            self.bytes as f64 / seconds
        }
    }

    /// Very rough remaining time based on pages completed so far.
    pub fn eta(&self) -> Option<Duration> {
        if self.completed == 0 || self.completed >= self.total {
            return None;
        }
        let remaining = (self.total - self.completed) as f64;
        Some(Duration::from_secs_f64(
            self.elapsed.as_secs_f64() * remaining / self.completed as f64,
        ))
    }
}

fn no_progress(_: &DownloadProgress) {}

/// Prefix page file names with the chapter number only when multiple chapters
/// share the same directory (the new flat album default).
fn chapter_file_prefix(photo: &PhotoDetail, options: &DownloadOptions) -> String {
    let multiple_chapters = photo
        .from_album
        .as_ref()
        .map(|album| album.episodes.len() > 1)
        .unwrap_or(false);
    if multiple_chapters && options.dir_rule.photo_path.trim().is_empty() {
        format!("{:03}_", photo.display_index())
    } else {
        String::new()
    }
}

impl JmClient {
    /// Download every chapter of an album.
    ///
    /// Metadata requests are sequential; images inside a chapter are downloaded
    /// with `options.image_threads` workers.
    pub fn download_album(
        &self,
        album_id: impl ToString,
        options: &DownloadOptions,
    ) -> Result<DownloadReport> {
        self.download_album_with_progress(album_id, options, no_progress)
    }

    /// Like [`JmClient::download_album`], but calls `progress` after every
    /// finished page (and once at the start of each chapter).
    pub fn download_album_with_progress<F>(
        &self,
        album_id: impl ToString,
        options: &DownloadOptions,
        progress: F,
    ) -> Result<DownloadReport>
    where
        F: Fn(&DownloadProgress) + Sync,
    {
        let album = self.album(album_id)?;
        self.download_album_detail_with_progress(&album, options, progress)
    }

    /// Download chapters of an album that was already fetched.
    pub fn download_album_detail(
        &self,
        album: &AlbumDetail,
        options: &DownloadOptions,
    ) -> Result<DownloadReport> {
        self.download_album_detail_with_progress(album, options, no_progress)
    }

    /// Like [`JmClient::download_album_detail`], with per-page progress callbacks.
    pub fn download_album_detail_with_progress<F>(
        &self,
        album: &AlbumDetail,
        options: &DownloadOptions,
        progress: F,
    ) -> Result<DownloadReport>
    where
        F: Fn(&DownloadProgress) + Sync,
    {
        let chapter_total = album.episodes.len();
        let mut combined = DownloadReport::default();
        for (index, episode) in album.episodes.iter().enumerate() {
            let mut photo = match self.photo_with_options(&episode.photo_id, false, false) {
                Ok(photo) => photo,
                Err(err) => {
                    combined.failures.push(DownloadFailure {
                        index: episode.index as usize,
                        file_name: episode.photo_id.clone(),
                        error: format!("chapter metadata: {err}"),
                    });
                    continue;
                }
            };
            if photo.from_album.is_none() {
                photo.from_album = Some(Box::new(album.clone()));
            }
            if photo.tags.is_empty() {
                photo.tags = album.tags.clone();
            }
            let report = self.download_photo_detail_progress(
                &photo,
                options,
                index + 1,
                chapter_total,
                &progress,
            )?;
            combined.files.extend(report.files);
            combined.skipped += report.skipped;
            combined.failures.extend(report.failures);
        }
        Ok(combined)
    }

    /// Download one chapter with its album metadata and scramble id.
    pub fn download_photo(
        &self,
        photo_id: impl ToString,
        options: &DownloadOptions,
    ) -> Result<DownloadReport> {
        self.download_photo_with_progress(photo_id, options, no_progress)
    }

    /// Like [`JmClient::download_photo`], with per-page progress callbacks.
    pub fn download_photo_with_progress<F>(
        &self,
        photo_id: impl ToString,
        options: &DownloadOptions,
        progress: F,
    ) -> Result<DownloadReport>
    where
        F: Fn(&DownloadProgress) + Sync,
    {
        let photo = self.photo_with_options(photo_id, true, false)?;
        self.download_photo_detail_progress(&photo, options, 1, 1, &progress)
    }

    /// Download a chapter that was already fetched.
    pub fn download_photo_detail(
        &self,
        photo: &PhotoDetail,
        options: &DownloadOptions,
    ) -> Result<DownloadReport> {
        self.download_photo_detail_with_progress(photo, options, no_progress)
    }

    /// Like [`JmClient::download_photo_detail`], with per-page progress callbacks.
    pub fn download_photo_detail_with_progress<F>(
        &self,
        photo: &PhotoDetail,
        options: &DownloadOptions,
        progress: F,
    ) -> Result<DownloadReport>
    where
        F: Fn(&DownloadProgress) + Sync,
    {
        self.download_photo_detail_progress(photo, options, 1, 1, &progress)
    }

    fn download_photo_detail_progress<F>(
        &self,
        photo: &PhotoDetail,
        options: &DownloadOptions,
        chapter_index: usize,
        chapter_total: usize,
        progress: &F,
    ) -> Result<DownloadReport>
    where
        F: Fn(&DownloadProgress) + Sync,
    {
        let mut photo = photo.clone();
        if photo.pages.is_empty() {
            return Err(Error::InvalidInput(format!(
                "chapter {} has no pages",
                photo.photo_id
            )));
        }
        let dir = options
            .dir_rule
            .resolve(photo.from_album.as_deref(), &photo)?;
        let file_prefix = chapter_file_prefix(&photo, options);

        // Fast path: every page is already on disk. This avoids fetching the
        // scramble id and skips the whole chapter even on a fresh process.
        if !options.overwrite {
            let existing: Vec<PathBuf> = photo
                .pages
                .iter()
                .map(|name| dir.join(format!("{file_prefix}{name}")))
                .collect();
            if existing.iter().all(|path| path.is_file()) {
                let report = DownloadReport {
                    files: existing,
                    skipped: photo.pages.len(),
                    ..DownloadReport::default()
                };
                return Ok(report);
            }
        }

        if photo.scramble_id.is_none() {
            photo.scramble_id = Some(self.fetch_scramble_id(&photo.photo_id)?);
        }
        if photo.image_domain.is_none() {
            photo.image_domain = Some(self.current_image_host());
        }
        fs::create_dir_all(&dir)?;

        let images = photo.images();
        let threads = options.image_threads.clamp(1, 64).min(images.len().max(1));
        let next = AtomicUsize::new(0);
        let completed = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let skipped = AtomicUsize::new(0);
        let byte_count = AtomicU64::new(0);
        let progress_lock = Mutex::new(());
        type PageResult = std::result::Result<(PathBuf, bool), String>;
        let results: Mutex<Vec<Option<PageResult>>> =
            Mutex::new((0..images.len()).map(|_| None).collect());
        let started = Instant::now();

        let emit = |completed: usize, failed: usize, bytes: u64| {
            let event = DownloadProgress {
                photo_id: photo.photo_id.clone(),
                photo_name: photo.name.clone(),
                chapter_index,
                chapter_total,
                completed,
                total: images.len(),
                failed,
                bytes,
                elapsed: started.elapsed(),
            };
            let _guard = progress_lock.lock().unwrap();
            progress(&event);
        };
        emit(0, 0, 0);

        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= images.len() {
                        break;
                    }
                    let image = &images[i];
                    let outcome = self
                        .save_image(image, &dir, options.decode, options.overwrite, &file_prefix)
                        .map_err(|e| e.to_string());
                    let (is_ok, downloaded, was_skipped) = match &outcome {
                        Ok((_, bytes, skipped)) => (true, *bytes, *skipped),
                        Err(_) => (false, 0, false),
                    };
                    if is_ok {
                        byte_count.fetch_add(downloaded, Ordering::SeqCst);
                        if was_skipped {
                            skipped.fetch_add(1, Ordering::SeqCst);
                        }
                    } else {
                        failed.fetch_add(1, Ordering::SeqCst);
                    }
                    let done = completed.fetch_add(1, Ordering::SeqCst) + 1;
                    let snapshot_bytes = byte_count.load(Ordering::SeqCst);
                    let snapshot_failed = failed.load(Ordering::SeqCst);
                    emit(done, snapshot_failed, snapshot_bytes);
                    results.lock().unwrap()[i] =
                        Some(outcome.map(|(path, _, skipped)| (path, skipped)));
                });
            }
        });

        let mut report = DownloadReport {
            skipped: skipped.load(Ordering::SeqCst),
            ..DownloadReport::default()
        };
        for (i, outcome) in results.into_inner().unwrap().into_iter().enumerate() {
            let image = &images[i];
            match outcome {
                Some(Ok((path, _))) => report.files.push(path),
                Some(Err(error)) => report.failures.push(DownloadFailure {
                    index: image.index,
                    file_name: format!("{file_prefix}{}", image.filename()),
                    error,
                }),
                None => report.failures.push(DownloadFailure {
                    index: image.index,
                    file_name: format!("{file_prefix}{}", image.filename()),
                    error: "download worker produced no result".into(),
                }),
            }
        }
        Ok(report)
    }

    fn save_image(
        &self,
        image: &ImageDetail,
        dir: &Path,
        decode: bool,
        overwrite: bool,
        file_prefix: &str,
    ) -> Result<(PathBuf, u64, bool)> {
        let path = dir.join(format!("{file_prefix}{}", image.filename()));
        if path.exists() && !overwrite {
            return Ok((path, 0, true));
        }

        let bytes = self.get_image(&image.download_url())?;
        let downloaded = bytes.len() as u64;
        let num = if decode { image.decode_num() } else { 0 };

        let tmp_name = format!(
            ".jm_tmp_{}_{}_{}.part",
            std::process::id(),
            image.index,
            image.file_name
        );
        let tmp_path = dir.join(tmp_name);
        let result = (|| -> Result<()> {
            if num > 0 {
                let decoded = decode_image_bytes(&bytes, num, &image.suffix)?;
                write_bytes(&tmp_path, &decoded)?;
            } else {
                write_bytes(&tmp_path, &bytes)?;
            }
            if overwrite && path.exists() {
                fs::remove_file(&path)?;
            }
            fs::rename(&tmp_path, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result.map(|_| (path, downloaded, false))
    }
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    // Flush the userspace buffer but do not fsync every image: on Android
    // storage a per-file fsync can dominate the whole download time, and the
    // final rename below already provides atomic file creation.
    file.flush()?;
    Ok(())
}

// ----------------------------------------------------------------------
// Image unscrambling
// ----------------------------------------------------------------------

/// Decode the vertical strip shuffle and re-encode in the format implied by
/// `suffix` (`.jpg`, `.png`, `.webp`).
///
/// The exact row mapping follows the Python implementation:
/// strips are read from the bottom and written from the top, with the
/// `height % num` remainder attached to the first strip.
pub fn decode_image_bytes(bytes: &[u8], num: u32, suffix: &str) -> Result<Vec<u8>> {
    if num == 0 {
        return Ok(bytes.to_vec());
    }
    let source = image::load_from_memory(bytes)
        .map_err(|e| Error::Image(format!("cannot decode image: {e}")))?;
    let (width, height) = source.dimensions();
    if width == 0 || height == 0 {
        return Err(Error::Image("image has zero dimensions".into()));
    }
    let output = unscramble_strips(&source, num)?;
    let format = image::ImageFormat::from_extension(suffix.trim_start_matches('.'))
        .ok_or_else(|| Error::Image(format!("unsupported output format: {suffix}")))?;
    let mut buffer = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(output)
        .write_to(&mut buffer, format)
        .map_err(|e| Error::Image(format!("cannot encode image as {suffix}: {e}")))?;
    Ok(buffer.into_inner())
}

fn unscramble_strips(source: &DynamicImage, num: u32) -> Result<RgbImage> {
    let (width, height) = source.dimensions();
    if num == 0 {
        return Err(Error::Image("strip count must be > 0".into()));
    }
    let over = height % num;
    let part = height / num;
    let rgb = source.to_rgb8();
    let mut output = RgbImage::new(width, height);

    for i in 0..num {
        let mut rows = part;
        let y_src = height - (part * (i + 1)) - over;
        let mut y_dst = part * i;
        if i == 0 {
            rows += over;
        } else {
            y_dst += over;
        }
        for row in 0..rows {
            let src_y = y_src + row;
            let dst_y = y_dst + row;
            if src_y >= height || dst_y >= height {
                continue;
            }
            for x in 0..width {
                output.put_pixel(x, dst_y, *rgb.get_pixel(x, src_y));
            }
        }
    }
    Ok(output)
}

// ----------------------------------------------------------------------
// Path templates
// ----------------------------------------------------------------------

type TemplateContext = HashMap<&'static str, String>;

fn template_context(album: Option<&AlbumDetail>, photo: &PhotoDetail) -> TemplateContext {
    let mut ctx = TemplateContext::new();
    if let Some(album) = album {
        ctx.insert("album_id", album.album_id.clone());
        ctx.insert("album_name", album.name.clone());
        ctx.insert("author", album.author().to_string());
        ctx.insert("tags", album.tags.join(","));
        ctx.insert("page_count", album.page_count.to_string());
        ctx.insert("works", album.works.join(","));
        ctx.insert("actors", album.actors.join(","));
        ctx.insert("album_scramble_id", album.scramble_id.clone());
    } else {
        ctx.insert("album_id", photo.album_id());
        ctx.insert("album_name", photo.name.clone());
        ctx.insert("author", photo.author().to_string());
        ctx.insert("tags", photo.tags.join(","));
        ctx.insert("page_count", photo.pages.len().to_string());
    }
    ctx.insert("series_id", photo.series_id.clone());
    ctx.insert("photo_id", photo.photo_id.clone());
    ctx.insert("photo_name", photo.name.clone());
    ctx.insert("title", photo.name.clone());
    ctx.insert("index", photo.display_index().to_string());
    ctx.insert("sort", photo.sort.to_string());
    ctx.insert("photo_page_count", photo.pages.len().to_string());
    ctx
}

fn render_template(template: &str, ctx: &TemplateContext) -> Result<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return Err(Error::InvalidInput(format!(
                "unclosed placeholder in path template: {template}"
            )));
        };
        let token = &after[..end];
        let (name, spec) = match token.split_once(':') {
            Some((name, spec)) => (name.trim(), Some(spec.trim())),
            None => (token.trim(), None),
        };
        let value = ctx.get(name).ok_or_else(|| {
            Error::InvalidInput(format!("unknown placeholder `{{{name}}}` in path template"))
        })?;
        let value = sanitize_placeholder(value);
        out.push_str(&format_value(&value, spec)?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn format_value(value: &str, spec: Option<&str>) -> Result<String> {
    let Some(spec) = spec.filter(|s| !s.is_empty()) else {
        return Ok(value.to_string());
    };
    if let Ok(number) = value.parse::<i64>() {
        let (zero, width_text) = match spec.strip_prefix('0') {
            Some(rest) => (true, rest),
            None => (false, spec),
        };
        if let Ok(width) = width_text.parse::<usize>() {
            if zero {
                return Ok(format!("{:0width$}", number, width = width));
            }
            return Ok(format!("{:width$}", number, width = width));
        }
    }
    Err(Error::InvalidInput(format!(
        "unsupported format specifier `:{spec}`"
    )))
}

fn sanitize_placeholder(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch == '/'
                || ch == '\\'
                || ch.is_control()
                || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

fn sanitize_component(component: &str) -> String {
    let replaced: String = component
        .chars()
        .map(|ch| {
            if ch == '/'
                || ch == '\\'
                || ch.is_control()
                || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = replaced.trim();
    if trimmed == "." || trimmed == ".." {
        return "_".to_string();
    }
    let trimmed = trimmed.trim_end_matches('.').trim();
    trimmed.chars().take(180).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ImageDetail;

    fn photo() -> PhotoDetail {
        PhotoDetail {
            photo_id: "77".into(),
            name: "Chapter/One".into(),
            series_id: "42".into(),
            sort: 3,
            tags: vec!["a".into(), "b".into()],
            scramble_id: Some("220980".into()),
            pages: vec!["00001.jpg".into(), "00002.jpg".into()],
            image_domain: Some("https://cdn.test".into()),
            author: Some("Alice".into()),
            from_album: None,
            query_params: None,
        }
    }

    #[test]
    fn renders_index_placeholders_and_sanitizes() {
        let p = photo();
        let ctx = template_context(None, &p);
        let rendered = render_template("{index:03} {photo_name} {author}", &ctx).unwrap();
        assert_eq!(rendered, "003 Chapter_One Alice");
        let dir = DirRule::new("/tmp/jm-test")
            .with_album_path("album-{album_id}")
            .with_photo_path("{index:03} {photo_name}");
        let resolved = dir.resolve(None, &p).unwrap();
        assert_eq!(
            resolved.to_string_lossy().replace('\\', "/"),
            "/tmp/jm-test/album-42/003 Chapter_One"
        );
    }

    #[test]
    fn default_rule_puts_images_in_one_album_folder() {
        let p = photo();
        let resolved = DirRule::new(".").resolve(None, &p).unwrap();
        assert_eq!(
            resolved.to_string_lossy().replace('\\', "/"),
            "./Chapter_One"
        );
        let options = DownloadOptions::default();
        assert_eq!(options.dir_rule.base_dir, PathBuf::from("."));
        assert!(options.dir_rule.photo_path.is_empty());
    }

    #[test]
    fn flat_multi_chapter_albums_get_a_page_prefix() {
        let mut p = photo();
        let episode = |index: u32| crate::entity::Episode {
            photo_id: "1".into(),
            index,
            title: String::new(),
        };
        p.from_album = Some(Box::new(AlbumDetail {
            episodes: vec![episode(1), episode(2)],
            ..AlbumDetail::default()
        }));
        let options = DownloadOptions::default();
        assert_eq!(chapter_file_prefix(&p, &options), "003_");
        let nested =
            DownloadOptions::default().dir_rule(DirRule::new(".").with_photo_path("{photo_name}"));
        assert_eq!(chapter_file_prefix(&p, &nested), "");
    }

    #[test]
    fn rejects_traversal_components() {
        assert_eq!(sanitize_component(".."), "_");
        assert_eq!(sanitize_component("a/b"), "a_b");
        assert_eq!(sanitize_component("a\\b"), "a_b");
    }

    #[test]
    fn unknown_placeholder_is_an_error() {
        let p = photo();
        let ctx = template_context(None, &p);
        assert!(render_template("{nope}", &ctx).is_err());
        assert!(render_template("{index", &ctx).is_err());
    }

    #[test]
    fn decode_num_uses_photo_id() {
        let image = ImageDetail::new(
            "500000",
            "220980",
            "https://cdn.test/media/photos/500000/00001.jpg",
            "00001.jpg",
            1,
            None,
        );
        assert_eq!(image.decode_num(), 12);
        assert_eq!(image.download_url(), image.url);

        // The MD5 input is the file name without its extension.
        let image = ImageDetail::new(
            "1480318",
            "220980",
            "https://cdn.test/media/photos/1480318/00001.webp",
            "00001.webp",
            1,
            None,
        );
        assert_eq!(image.decode_num(), 2);
    }

    #[test]
    fn progress_helpers_are_consistent() {
        let progress = DownloadProgress {
            photo_id: "1".into(),
            photo_name: "name".into(),
            chapter_index: 1,
            chapter_total: 1,
            completed: 2,
            total: 4,
            failed: 0,
            bytes: 2048,
            elapsed: Duration::from_secs(2),
        };
        assert_eq!(progress.percent(), 50.0);
        assert_eq!(progress.speed_bps(), 1024.0);
        assert_eq!(progress.eta(), Some(Duration::from_secs(2)));
    }

    #[test]
    fn decodes_vertical_strips() {
        // 2x6 image: rows 0..5 are distinct colours. Three strips, no remainder.
        let mut input = RgbImage::new(2, 6);
        for y in 0..6u32 {
            for x in 0..2u32 {
                input.put_pixel(x, y, image::Rgb([y as u8, y as u8, y as u8]));
            }
        }
        let output = unscramble_strips(&DynamicImage::ImageRgb8(input), 3).unwrap();
        let rows: Vec<u8> = (0..6).map(|y| output.get_pixel(1, y)[0]).collect();
        assert_eq!(rows, vec![4, 5, 2, 3, 0, 1]);
    }

    #[test]
    fn handles_remainder_rows() {
        let mut input = RgbImage::new(1, 7);
        for y in 0..7u32 {
            input.put_pixel(0, y, image::Rgb([y as u8, 0, 0]));
        }
        let output = unscramble_strips(&DynamicImage::ImageRgb8(input), 3).unwrap();
        let rows: Vec<u8> = (0..7).map(|y| output.get_pixel(0, y)[0]).collect();
        assert_eq!(rows, vec![4, 5, 6, 2, 3, 0, 1]);
    }

    #[test]
    fn complete_chapter_is_skipped_without_network_or_scramble() {
        let root = std::env::temp_dir().join(format!(
            "jmcomic-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let album_dir = root.join("Book");
        std::fs::create_dir_all(&album_dir).unwrap();
        std::fs::write(album_dir.join("00001.jpg"), b"1").unwrap();
        std::fs::write(album_dir.join("00002.jpg"), b"2").unwrap();

        let client = JmClient::new(
            crate::config::JmOption::api()
                .with_domains(["http://127.0.0.1:1"])
                .with_timeout(Duration::from_millis(30)),
        )
        .unwrap();
        let photo = PhotoDetail {
            photo_id: "77".into(),
            name: "Book".into(),
            series_id: "0".into(),
            sort: 1,
            pages: vec!["00001.jpg".into(), "00002.jpg".into()],
            scramble_id: None,
            image_domain: None,
            ..PhotoDetail::default()
        };
        let report = client
            .download_photo_detail(&photo, &DownloadOptions::new(&root))
            .unwrap();
        assert_eq!(report.files.len(), 2);
        assert_eq!(report.skipped, 2);
        assert!(report.failures.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
