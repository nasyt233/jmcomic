//! Package image files into ZIP or PDF archives, with optional passwords.

use crate::error::{Error, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif"];

/// Output archive format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackFormat {
    Zip,
    Pdf,
}

impl PackFormat {
    /// Parse `zip` or `pdf` (case-insensitive).
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "zip" => Ok(Self::Zip),
            "pdf" => Ok(Self::Pdf),
            other => Err(Error::InvalidInput(format!(
                "unsupported pack format: {other} (expected zip or pdf)"
            ))),
        }
    }

    /// File extension without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Pdf => "pdf",
        }
    }
}

/// Result of a packaging operation.
#[derive(Debug, Clone)]
pub struct PackReport {
    /// Archive path that was written.
    pub output: PathBuf,
    /// Number of images put into the archive.
    pub files: usize,
    /// Archive size in bytes.
    pub bytes: u64,
}

impl PackReport {
    fn new(output: &Path, files: usize) -> Result<Self> {
        Ok(Self {
            output: output.to_path_buf(),
            files,
            bytes: fs::metadata(output)?.len(),
        })
    }
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            walk(&path, out)?;
        } else if file_type.is_file() && is_image(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn expand(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for input in inputs {
        let metadata = fs::metadata(input)
            .map_err(|err| Error::Pack(format!("{}: {err}", input.display())))?;
        if metadata.is_dir() {
            walk(input, &mut files)?;
        } else if metadata.is_file() {
            if is_image(input) {
                files.push(input.clone());
            } else {
                return Err(Error::Pack(format!(
                    "not an image file: {}",
                    input.display()
                )));
            }
        } else {
            return Err(Error::Pack(format!(
                "unsupported input: {}",
                input.display()
            )));
        }
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        return Err(Error::Pack("no image files found".into()));
    }
    Ok(files)
}

fn absolute(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|dir| dir.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

fn common_ancestor(a: &Path, b: &Path) -> PathBuf {
    let b_ancestors: Vec<&Path> = b.ancestors().collect();
    a.ancestors()
        .find(|ancestor| b_ancestors.contains(ancestor))
        .unwrap_or_else(|| Path::new(""))
        .to_path_buf()
}

fn common_base(inputs: &[PathBuf]) -> PathBuf {
    let absolute_inputs: Vec<PathBuf> = inputs.iter().map(|path| absolute(path)).collect();
    let mut base = absolute_inputs
        .first()
        .cloned()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    for path in absolute_inputs.iter().skip(1) {
        base = common_ancestor(&base, path);
    }
    if base.is_file() {
        base.parent().map(Path::to_path_buf).unwrap_or(base)
    } else {
        base
    }
}

fn entry_name(file: &Path, base: &Path) -> String {
    let file = absolute(file);
    let base = absolute(base);
    let relative = file
        .strip_prefix(&base)
        .ok()
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| {
            file.file_name()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("image"))
        });
    relative
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string()
}

/// Recursively collect image files from paths and package them into one archive.
///
/// Directories are expanded recursively; non-image files are ignored inside
/// directories but rejected when passed directly. ZIP entry names are relative
/// to the common parent of the inputs.
pub fn pack_paths(
    inputs: &[PathBuf],
    output: &Path,
    format: PackFormat,
    password: Option<&str>,
) -> Result<PackReport> {
    let files = expand(inputs)?;
    let base = common_base(inputs);
    pack_files(&files, &base, output, format, password)
}

/// Package an explicit list of image files.
///
/// `base` is used to build ZIP entry names; files outside `base` fall back to
/// their file name.
pub fn pack_files(
    files: &[PathBuf],
    base: &Path,
    output: &Path,
    format: PackFormat,
    password: Option<&str>,
) -> Result<PackReport> {
    if files.is_empty() {
        return Err(Error::Pack("no image files to pack".into()));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let password = password.filter(|value| !value.is_empty());
    match format {
        PackFormat::Zip => write_zip(files, base, output, password)?,
        PackFormat::Pdf => write_pdf(files, output, password)?,
    }
    PackReport::new(output, files.len())
}

fn unique_entry_names(files: &[PathBuf], base: &Path) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut names = Vec::with_capacity(files.len());
    for file in files {
        let original = entry_name(file, base);
        let mut name = original.clone();
        let mut counter = 2;
        while !used.insert(name.clone()) {
            let path = Path::new(&original);
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
            let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let directory = path.parent().filter(|p| !p.as_os_str().is_empty());
            let file_name = if extension.is_empty() {
                format!("{stem}-{counter}")
            } else {
                format!("{stem}-{counter}.{extension}")
            };
            name = match directory {
                Some(dir) => format!("{}/{file_name}", dir.to_string_lossy().replace('\\', "/")),
                None => file_name,
            };
            counter += 1;
        }
        names.push(name);
    }
    names
}

fn write_zip(files: &[PathBuf], base: &Path, output: &Path, password: Option<&str>) -> Result<()> {
    let file = File::create(output)?;
    let mut writer = ZipWriter::new(file);
    for (path, name) in files.iter().zip(unique_entry_names(files, base)) {
        let data = fs::read(path)?;
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let result = match password {
            Some(password) => {
                let encrypted = options.with_aes_encryption(AesMode::Aes256, password);
                writer
                    .start_file(name, encrypted)
                    .and_then(|_| writer.write_all(&data).map_err(Into::into))
            }
            None => writer
                .start_file(name, options)
                .and_then(|_| writer.write_all(&data).map_err(Into::into)),
        };
        result.map_err(|err| Error::Pack(format!("zip: {err}")))?;
    }
    writer
        .finish()
        .map_err(|err| Error::Pack(format!("zip: {err}")))?;
    Ok(())
}

fn rgb_image(image: DynamicImage) -> RgbImage {
    let rgba = image.to_rgba8();
    let mut rgb = RgbImage::new(rgba.width(), rgba.height());
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let alpha = pixel[3] as u32;
        let blend =
            |channel: u8| -> u8 { ((channel as u32 * alpha + 255 * (255 - alpha)) / 255) as u8 };
        rgb.put_pixel(
            x,
            y,
            Rgb([blend(pixel[0]), blend(pixel[1]), blend(pixel[2])]),
        );
    }
    rgb
}

fn image_to_jpeg(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let data = fs::read(path)?;
    let image = image::load_from_memory(&data)
        .map_err(|err| Error::Pack(format!("{}: {err}", path.display())))?;
    let image = DynamicImage::ImageRgb8(rgb_image(image));
    let (width, height) = image.dimensions();
    let mut jpeg = Vec::new();
    let mut cursor = Cursor::new(&mut jpeg);
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, 90);
    encoder
        .encode_image(&image)
        .map_err(|err| Error::Pack(format!("{}: {err}", path.display())))?;
    Ok((width, height, jpeg))
}

fn write_pdf(files: &[PathBuf], output: &Path, password: Option<&str>) -> Result<()> {
    const MAX_WIDTH: f32 = 595.28; // A4 in PDF points
    const MAX_HEIGHT: f32 = 841.89;

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut page_ids = Vec::with_capacity(files.len());

    for file in files {
        let (width, height, jpeg) = image_to_jpeg(file)?;
        let scale = (MAX_WIDTH / width as f32).min(MAX_HEIGHT / height as f32);
        let page_width = width as f32 * scale;
        let page_height = height as f32 * scale;

        let image_dict = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width as i64,
            "Height" => height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        };
        let image_id = doc.add_object(Stream::new(image_dict, jpeg));
        let content = format!("q\n{page_width:.2} 0 0 {page_height:.2} 0 0 cm\n/Im0 Do\nQ\n");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), page_width.into(), page_height.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! {
                    "Im0" => image_id,
                },
            },
            "Contents" => content_id,
        });
        page_ids.push(page_id);
    }

    let kids: Vec<Object> = page_ids.iter().map(|id| Object::Reference(*id)).collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_ids.len() as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    // PDF encryption derives its key from the first trailer /ID entry.
    let seed = format!(
        "{}:{}:{}",
        output.display(),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let id_bytes = hex::decode(crate::crypto::md5_hex(&seed)).unwrap_or_else(|_| vec![0; 16]);
    let id_object = Object::String(id_bytes, StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id_object.clone(), id_object]);

    if let Some(password) = password {
        let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
        let version = EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: password,
            user_password: password,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version)
            .map_err(|err| Error::Pack(format!("pdf encrypt: {err}")))?;
        doc.encrypt(&state)
            .map_err(|err| Error::Pack(format!("pdf encrypt: {err}")))?;
    }

    doc.save(output)
        .map_err(|err| Error::Pack(format!("pdf save: {err}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "jmcomic-pack-{}-{}-{}",
            name,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_images(dir: &Path, count: usize) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for index in 0..count {
            let mut image = RgbImage::new(40, 80);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = Rgb([(x * 5) as u8, index as u8 * 80, (y * 3) as u8]);
            }
            let path = dir.join(format!("{index:02}.png"));
            DynamicImage::ImageRgb8(image)
                .save_with_format(&path, ImageFormat::Png)
                .unwrap();
            files.push(path);
        }
        files
    }

    #[test]
    fn packs_zip_with_and_without_password() {
        let dir = temp_dir("zip");
        let files = make_images(&dir, 2);
        let base = dir.clone();
        let zip_path = dir.join("out.zip");
        let report = pack_files(&files, &base, &zip_path, PackFormat::Zip, None).unwrap();
        assert_eq!(report.files, 2);
        let archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);

        let encrypted = dir.join("encrypted.zip");
        let report =
            pack_files(&files, &base, &encrypted, PackFormat::Zip, Some("secret")).unwrap();
        assert_eq!(report.files, 2);
        let archive = zip::ZipArchive::new(File::open(&encrypted).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn packs_pdf_with_and_without_password() {
        let dir = temp_dir("pdf");
        let files = make_images(&dir, 2);
        let pdf_path = dir.join("out.pdf");
        let report = pack_files(&files, &dir, &pdf_path, PackFormat::Pdf, None).unwrap();
        assert_eq!(report.files, 2);
        let doc = Document::load(&pdf_path).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        assert!(!doc.is_encrypted());

        let encrypted = dir.join("encrypted.pdf");
        let report = pack_files(&files, &dir, &encrypted, PackFormat::Pdf, Some("secret")).unwrap();
        assert_eq!(report.files, 2);
        let doc = Document::load(&encrypted).unwrap();
        assert!(doc.is_encrypted());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pack_paths_walks_directories_and_orders_names() {
        let dir = temp_dir("walk");
        let nested = dir.join("chapter");
        fs::create_dir_all(&nested).unwrap();
        let files = make_images(&nested, 2);
        fs::write(dir.join("notes.txt"), b"ignore me").unwrap();
        let zip_path = dir.join("out.zip");
        let report =
            pack_paths(std::slice::from_ref(&dir), &zip_path, PackFormat::Zip, None).unwrap();
        assert_eq!(report.files, 2);
        let archive = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["chapter/00.png", "chapter/01.png"]);
        assert!(files.iter().all(|path| path.exists()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_empty_and_bad_format() {
        let dir = temp_dir("empty");
        assert!(pack_paths(
            std::slice::from_ref(&dir),
            &dir.join("x.zip"),
            PackFormat::Zip,
            None
        )
        .is_err());
        assert!(PackFormat::parse("rar").is_err());
        assert_eq!(PackFormat::parse("PDF").unwrap(), PackFormat::Pdf);
        fs::remove_dir_all(dir).unwrap();
    }
}
