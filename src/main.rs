//! `jmcomic` terminal tool: search and download.

use jmcomic::{
    order, pack_files, pack_paths, parse_id, time_range, AlbumDetail, DirRule, DownloadOptions,
    DownloadProgress, DownloadReport, JmClient, JmOption, PackFormat, PhotoDetail, SearchPage,
    SearchQuery,
};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::Duration;

const HELP: &str = "\
jmcomic - JMComic 终端工具

用法:
  jmcomic <ID>... [选项]              下载本子
  jmcomic photo <章节ID>... [选项]    下载单个章节
  jmcomic search <关键词> [选项]      搜索
  jmcomic info <ID>                   查看本子详细信息
  jmcomic download <ID>... [选项]     显式下载本子
  jmcomic pack <路径>... --pack <格式> [选项]  打包已有图片

ID 支持:
  500000  JM500000  500000jm  #500000  /album/500000  ?id=500000

选项:
  -o, --output <DIR>      输出根目录（默认当前目录）
  -j, --threads <N>       每章图片并发数，1-64（默认 16）
      --no-decode         不还原打乱图片
      --overwrite         覆盖已有文件
      --pack <FORMAT>     下载后打包为 zip 或 pdf（别名 --format）
      --password <PWD>    压缩包/PDF 密码，默认无
      --archive <FILE>    指定 zip/pdf 输出路径
      --domain <HOST>     指定 API 域名，可重复
      --timeout <SECS>    请求超时（默认 30）
      --retries <N>       失败重试次数（默认 3）
      --proxy <URL>       HTTP(S) 代理
      --user-agent <UA>   自定义 User-Agent

搜索选项:
      --page <N>          页码（默认 1）
      --order <O>         排序：mr old mv mp tf tr md
      --time <T>          时间：t w m a
      --year <Y>          年份
      --month <M>         月份，配合 --year

示例:
  jmcomic 500000
  jmcomic JM500000 -o ./downloads -j 8
  jmcomic 500000jm
  jmcomic info 500000
  jmcomic 500000 --pack zip
  jmcomic 500000 --pack pdf --password 1234
  jmcomic pack ./本子名 --pack zip --archive 500000.zip
  jmcomic photo 500001
  jmcomic search 关键词 --page 2 --order tf --time m
";
#[derive(Debug, Clone)]
struct Options {
    output: PathBuf,
    threads: u16,
    no_decode: bool,
    overwrite: bool,
    domains: Vec<String>,
    timeout: u64,
    retries: u16,
    proxy: Option<String>,
    user_agent: Option<String>,
    page: u32,
    order: String,
    time: String,
    year: Option<i32>,
    month: Option<u8>,
    pack: Option<PackFormat>,
    password: Option<String>,
    archive: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output: PathBuf::from("."),
            threads: 16,
            no_decode: false,
            overwrite: false,
            domains: Vec::new(),
            timeout: 30,
            retries: 3,
            proxy: None,
            user_agent: None,
            page: 1,
            order: order::LATEST.to_string(),
            time: time_range::ALL.to_string(),
            year: None,
            month: None,
            pack: None,
            password: None,
            archive: None,
        }
    }
}

#[derive(Debug)]
enum Command {
    Download { ids: Vec<String>, chapter: bool },
    Search { keyword: String },
    Info { id: String },
    Pack { inputs: Vec<PathBuf> },
}

#[derive(Debug)]
enum Parsed {
    Help,
    Version,
    Run(Box<Options>, Command),
}

fn next_arg(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("{flag} 需要一个参数"))
}

fn parse_number<T>(value: &str, flag: &str, min: T, max: T) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display,
{
    let parsed: T = value
        .parse()
        .map_err(|_| format!("{flag} 的值无效: {value}"))?;
    if parsed < min || parsed > max {
        return Err(format!("{flag} 超出范围 [{min}, {max}]: {value}"));
    }
    Ok(parsed)
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut options = Options::default();
    let mut positionals: Vec<String> = Vec::new();
    let mut after_separator = false;
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();
        if after_separator {
            positionals.push(arg.to_string());
            i += 1;
            continue;
        }
        if arg == "--" {
            after_separator = true;
            i += 1;
            continue;
        }
        if arg == "-h" || arg == "--help" {
            return Ok(Parsed::Help);
        }
        if arg == "-V" || arg == "--version" {
            return Ok(Parsed::Version);
        }

        // -oDIR / -jN attached short forms.
        if arg.starts_with("-o") && arg.len() > 2 && !arg.starts_with("--") {
            options.output = PathBuf::from(&arg[2..]);
            i += 1;
            continue;
        }
        if arg.starts_with("-j") && arg.len() > 2 && !arg.starts_with("--") {
            options.threads = parse_number(&arg[2..], "-j", 1, 64)?;
            i += 1;
            continue;
        }

        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (arg, None),
        };
        if inline.is_some()
            && matches!(name, "--no-decode" | "--overwrite" | "--help" | "--version")
        {
            return Err(format!("{name} 不接受参数"));
        }
        let value = |i: &mut usize, flag: &str| -> Result<String, String> {
            match inline {
                Some(value) => Ok(value.to_string()),
                None => next_arg(args, i, flag),
            }
        };

        match name {
            "-o" | "--output" => {
                options.output = PathBuf::from(value(&mut i, "--output")?);
            }
            "-j" | "--threads" => {
                options.threads = parse_number(&value(&mut i, "--threads")?, "--threads", 1, 64)?;
            }
            "--no-decode" => options.no_decode = true,
            "--overwrite" => options.overwrite = true,
            // Flat layout is the default now; keep the old flag as a no-op.
            "--flat" => {}
            "--domain" => options.domains.push(value(&mut i, "--domain")?),
            "--timeout" => {
                options.timeout = parse_number(&value(&mut i, "--timeout")?, "--timeout", 1, 600)?;
            }
            "--retries" => {
                options.retries = parse_number(&value(&mut i, "--retries")?, "--retries", 0, 20)?;
            }
            "--proxy" => options.proxy = Some(value(&mut i, "--proxy")?),
            "--user-agent" => options.user_agent = Some(value(&mut i, "--user-agent")?),
            "--page" => {
                options.page = parse_number(&value(&mut i, "--page")?, "--page", 1, 100_000)?;
            }
            "--order" => options.order = value(&mut i, "--order")?,
            "--time" => options.time = value(&mut i, "--time")?,
            "--year" => {
                options.year = Some(parse_number(
                    &value(&mut i, "--year")?,
                    "--year",
                    1970,
                    9999,
                )?);
            }
            "--month" => {
                options.month = Some(parse_number(&value(&mut i, "--month")?, "--month", 1, 12)?);
            }
            "--pack" | "--format" => {
                let raw = value(&mut i, "--pack")?;
                options.pack = Some(PackFormat::parse(&raw).map_err(|err| err.to_string())?);
            }
            "--password" => options.password = Some(value(&mut i, "--password")?),
            "--archive" => options.archive = Some(PathBuf::from(value(&mut i, "--archive")?)),
            _ if name.starts_with('-') && name != "-" => {
                return Err(format!("未知选项: {name}"));
            }
            _ => {
                positionals.push(arg.to_string());
            }
        }
        i += 1;
    }

    let Some(first) = positionals.first().cloned() else {
        return Err("缺少本子 ID 或子命令，使用 --help 查看用法".to_string());
    };

    let command = match first.as_str() {
        "help" => return Ok(Parsed::Help),
        "download" | "d" | "dl" | "album" | "a" => {
            let ids: Vec<String> = positionals.into_iter().skip(1).collect();
            if ids.is_empty() {
                return Err("download 至少需要一个 ID".to_string());
            }
            Command::Download {
                ids,
                chapter: false,
            }
        }
        "photo" | "p" | "chapter" => {
            let ids: Vec<String> = positionals.into_iter().skip(1).collect();
            if ids.is_empty() {
                return Err("photo 至少需要一个章节 ID".to_string());
            }
            Command::Download { ids, chapter: true }
        }
        "search" | "s" => {
            let mut rest = positionals.into_iter().skip(1);
            let Some(keyword) = rest.next() else {
                return Err("search 需要一个关键词".to_string());
            };
            if rest.next().is_some() {
                return Err("search 只接受一个关键词；包含空格的词请加引号".to_string());
            }
            Command::Search { keyword }
        }
        "info" | "i" => {
            let mut rest = positionals.into_iter().skip(1);
            let Some(id) = rest.next() else {
                return Err("info 需要一个本子 ID".to_string());
            };
            if rest.next().is_some() {
                return Err("info 只接受一个 ID".to_string());
            }
            Command::Info { id }
        }
        "pack" => {
            let inputs: Vec<PathBuf> = positionals.into_iter().skip(1).map(PathBuf::from).collect();
            if inputs.is_empty() {
                return Err("pack 至少需要一个文件或目录".to_string());
            }
            Command::Pack { inputs }
        }
        _ => Command::Download {
            ids: positionals,
            chapter: false,
        },
    };

    if options.month.is_some() && options.year.is_none() {
        return Err("--month 需要和 --year 一起使用".to_string());
    }
    if matches!(command, Command::Search { .. } | Command::Info { .. })
        && (options.pack.is_some() || options.password.is_some() || options.archive.is_some())
    {
        return Err("search/info 不支持 --pack / --password / --archive".to_string());
    }
    if matches!(command, Command::Pack { .. }) && options.pack.is_none() {
        return Err("pack 需要指定格式：--pack zip 或 --pack pdf".to_string());
    }
    if options.archive.is_some() && options.pack.is_none() {
        return Err("--archive 需要和 --pack / --format 一起使用".to_string());
    }
    if options.password.is_some() && options.pack.is_none() {
        return Err("--password 需要和 --pack / --format 一起使用".to_string());
    }
    if let Command::Download { ids, .. } = &command {
        if options.archive.is_some() && ids.len() != 1 {
            return Err("--archive 只能用于单个下载目标；多个目标请让工具自动命名".to_string());
        }
    }

    Ok(Parsed::Run(Box::new(options), command))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (options, command) = match parse_args(&args) {
        Ok(Parsed::Help) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Version) => {
            println!("jmcomic {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(Parsed::Run(options, command)) => (*options, command),
        Err(err) => {
            eprintln!("错误: {err}");
            eprintln!("使用 `jmcomic --help` 查看用法");
            return ExitCode::from(2);
        }
    };

    // Validate target ids before touching the network, so typos fail fast.
    let target_ids: Vec<&String> = match &command {
        Command::Download { ids, .. } => ids.iter().collect(),
        Command::Info { id } => vec![id],
        _ => Vec::new(),
    };
    for id in target_ids {
        if let Err(err) = parse_id(id) {
            eprintln!("错误: {err}");
            return ExitCode::from(1);
        }
    }

    if let Command::Pack { inputs } = &command {
        return match run_pack(inputs, &options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("打包失败: {err}");
                ExitCode::from(1)
            }
        };
    }

    let client = match build_client(&options) {
        Ok(client) => client,
        Err(err) => {
            eprintln!("创建客户端失败: {err}");
            if err.to_string().to_ascii_lowercase().contains("dns") {
                eprintln!(
                    "提示: Termux 原生环境请使用 Release 中的 termux-arm64 版本；linux-arm64 是给 proot/Linux 用的，可能无法在 Termux 中解析域名。"
                );
            }
            return ExitCode::from(1);
        }
    };

    let result = match command {
        Command::Download { ids, chapter } => run_downloads(&client, &ids, chapter, &options),
        Command::Search { keyword } => run_search(&client, &keyword, &options),
        Command::Info { id } => run_info(&client, &id),
        Command::Pack { .. } => unreachable!("handled above"),
    };

    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(err) => {
            eprintln!("错误: {err}");
            ExitCode::from(1)
        }
    }
}

fn build_client(args: &Options) -> jmcomic::Result<JmClient> {
    let mut option = JmOption::api()
        .with_retry_times(args.retries as usize)
        .with_timeout(Duration::from_secs(args.timeout));
    if !args.domains.is_empty() {
        option = option.with_domains(args.domains.clone());
    }
    if let Some(proxy) = &args.proxy {
        option = option.with_proxy(proxy);
    }
    if let Some(ua) = &args.user_agent {
        option = option.with_user_agent(ua);
    }
    JmClient::new(option)
}

struct ProgressReporter {
    tty: bool,
    current: Option<String>,
    last_quiet_percent: u32,
    line_active: bool,
}

impl ProgressReporter {
    fn new() -> Self {
        Self {
            tty: io::stdout().is_terminal(),
            current: None,
            last_quiet_percent: 0,
            line_active: false,
        }
    }

    fn update(&mut self, progress: &DownloadProgress) {
        let key = format!(
            "{}:{}:{}",
            progress.chapter_index, progress.chapter_total, progress.photo_id
        );
        if self.current.as_deref() != Some(key.as_str()) {
            if self.line_active {
                println!();
                self.line_active = false;
            }
            if progress.chapter_total > 1 {
                println!(
                    "    [{}/{}] {}",
                    progress.chapter_index,
                    progress.chapter_total,
                    one_line(&progress.photo_name)
                );
            }
            self.current = Some(key);
            self.last_quiet_percent = 0;
        }

        let line = progress_line(progress);
        if self.tty {
            print!("\r\x1b[2K    {line}");
            let _ = io::stdout().flush();
            self.line_active = true;
            if progress.completed >= progress.total {
                println!();
                self.line_active = false;
            }
        } else {
            let percent = progress.percent() as u32;
            if progress.completed >= progress.total || percent >= self.last_quiet_percent + 10 {
                println!("    {line}");
                self.last_quiet_percent = percent;
            }
        }
    }

    fn finish(&mut self) {
        if self.line_active {
            println!();
            self.line_active = false;
        }
    }
}

fn progress_line(progress: &DownloadProgress) -> String {
    const WIDTH: usize = 24;
    let percent = progress.percent().clamp(0.0, 100.0);
    let filled = ((percent / 100.0) * WIDTH as f64).round() as usize;
    let bar = format!("{}{}", "#".repeat(filled), "-".repeat(WIDTH - filled));
    let speed = format_bytes(progress.speed_bps());
    let eta = progress
        .eta()
        .map(format_duration)
        .unwrap_or_else(|| "--".to_string());
    let mut line = format!(
        "[{bar}] {percent:>3.0}% {}/{} | {speed}/s | ETA {eta}",
        progress.completed, progress.total
    );
    if progress.failed > 0 {
        line.push_str(&format!(" | 失败 {}", progress.failed));
    }
    line
}

fn format_bytes(bytes_per_second: f64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes_per_second;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{:.0} {}", value, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h{:02}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

fn run_downloads(
    client: &JmClient,
    ids: &[String],
    chapter: bool,
    args: &Options,
) -> jmcomic::Result<bool> {
    let album_options = DownloadOptions::new(&args.output)
        .dir_rule(DirRule::new(&args.output))
        .decode(!args.no_decode)
        .overwrite(args.overwrite)
        .image_threads(args.threads as usize);
    let photo_options = DownloadOptions::new(&args.output)
        .dir_rule(DirRule::flat(&args.output))
        .decode(!args.no_decode)
        .overwrite(args.overwrite)
        .image_threads(args.threads as usize);

    let mut all_ok = true;
    for id in ids {
        let kind = if chapter { "章节" } else { "本子" };
        println!("==> 下载{kind} {id}  ->  {}", args.output.display());
        let reporter = Mutex::new(ProgressReporter::new());
        let result = if chapter {
            match client.photo(id) {
                Ok(photo) => {
                    print_photo_info(&photo);
                    let progress = |event: &DownloadProgress| {
                        if let Ok(mut reporter) = reporter.lock() {
                            reporter.update(event);
                        }
                    };
                    client.download_photo_detail_with_progress(&photo, &photo_options, progress)
                }
                Err(err) => Err(err),
            }
        } else {
            match client.album(id) {
                Ok(album) => {
                    print_album_info(&album, Some(12));
                    let progress = |event: &DownloadProgress| {
                        if let Ok(mut reporter) = reporter.lock() {
                            reporter.update(event);
                        }
                    };
                    client.download_album_detail_with_progress(&album, &album_options, progress)
                }
                Err(err) => Err(err),
            }
        };
        if let Ok(mut reporter) = reporter.lock() {
            reporter.finish();
        }

        match result {
            Ok(report) => {
                all_ok &= print_report(&report);
                if !report.is_complete() {
                    eprintln!(
                        "{} 有 {} 项失败，排除网络问题后可重新运行（已存在文件会跳过）。",
                        id,
                        report.failures.len()
                    );
                }
                if let Some(format) = args.pack {
                    all_ok &= package_download(&report, id, args, format);
                }
            }
            Err(err) => {
                eprintln!("下载 {id} 失败: {err}");
                all_ok = false;
            }
        }
    }
    Ok(all_ok)
}

fn run_info(client: &JmClient, id: &str) -> jmcomic::Result<bool> {
    let album = client.album(id)?;
    print_album_info(&album, None);
    Ok(true)
}

fn print_album_info(album: &AlbumDetail, max_chapters: Option<usize>) {
    println!("本子: {}", one_line(&album.name));
    println!(
        "ID: {} | 系列: {} | 章节: {} | 总页数: {}",
        album.album_id,
        if album.series_id.is_empty() {
            "-"
        } else {
            &album.series_id
        },
        album.episodes.len(),
        album.page_count
    );
    println!("作者: {}", album.author());
    println!(
        "标签: {}",
        if album.tags.is_empty() {
            "-".to_string()
        } else {
            album.tags.join(", ")
        }
    );
    if !album.works.is_empty() || !album.actors.is_empty() {
        println!(
            "作品: {} | 登场人物: {}",
            if album.works.is_empty() {
                "-".to_string()
            } else {
                album.works.join(", ")
            },
            if album.actors.is_empty() {
                "-".to_string()
            } else {
                album.actors.join(", ")
            }
        );
    }
    println!(
        "上架: {} | 更新: {} | 点赞: {} | 观看: {} | 评论: {}",
        dash(&album.pub_date),
        dash(&album.update_date),
        dash(&album.likes),
        dash(&album.views),
        album.comment_count
    );
    if !album.description.is_empty() {
        println!("简介: {}", one_line(&album.description));
    }

    let total = album.episodes.len();
    let limit = max_chapters.unwrap_or(total);
    if limit > 0 {
        println!("章节:");
        for episode in album.episodes.iter().take(limit) {
            println!(
                "  {:>3}. [{}] {}",
                episode.index,
                episode.photo_id,
                one_line(&episode.title)
            );
        }
        if limit < total {
            println!("  ... 其余 {} 章省略", total - limit);
        }
    }
}

fn print_photo_info(photo: &PhotoDetail) {
    println!("章节: {}", one_line(&photo.name));
    println!(
        "ID: {} | 所属本子: {} | 页数: {} | 序号: {} | 作者: {}",
        photo.photo_id,
        photo.album_id(),
        photo.len(),
        photo.display_index(),
        photo.author()
    );
    if let Some(album) = &photo.from_album {
        println!("本子: {}", one_line(&album.name));
    }
    if !photo.tags.is_empty() {
        println!("标签: {}", photo.tags.join(", "));
    }
    println!(
        "打乱阈值: {} | 图片域名: {}",
        photo.scramble_id.as_deref().unwrap_or("-"),
        photo.image_domain.as_deref().unwrap_or("-")
    );
}

fn dash(text: &str) -> &str {
    if text.is_empty() {
        "-"
    } else {
        text
    }
}

fn package_download(report: &DownloadReport, id: &str, args: &Options, format: PackFormat) -> bool {
    if report.files.is_empty() {
        eprintln!("没有可打包的图片");
        return false;
    }
    if !report.is_complete() {
        eprintln!("存在失败项，将打包已成功下载的图片");
    }
    let output = match &args.archive {
        Some(path) => path.clone(),
        None => match parse_id(id) {
            Ok(numeric) => args
                .output
                .join(format!("{numeric}.{}", format.extension())),
            Err(err) => {
                eprintln!("无法生成归档文件名: {err}");
                return false;
            }
        },
    };
    match pack_files(
        &report.files,
        &args.output,
        &output,
        format,
        args.password.as_deref(),
    ) {
        Ok(pack) => {
            println!(
                "    打包: {}（{} 张，{} 字节）",
                pack.output.display(),
                pack.files,
                pack.bytes
            );
            true
        }
        Err(err) => {
            eprintln!("打包失败: {err}");
            false
        }
    }
}

fn run_pack(inputs: &[PathBuf], args: &Options) -> jmcomic::Result<()> {
    let format = args
        .pack
        .ok_or_else(|| jmcomic::Error::InvalidInput("pack requires --pack zip|pdf".into()))?;
    let output = match &args.archive {
        Some(path) => path.clone(),
        None => {
            let first = &inputs[0];
            let stem = if first.is_dir() {
                first.file_name()
            } else {
                first.file_stem()
            }
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("jmcomic");
            PathBuf::from(format!("{stem}.{}", format.extension()))
        }
    };
    let report = pack_paths(inputs, &output, format, args.password.as_deref())?;
    println!(
        "已打包: {}（{} 张，{} 字节）",
        report.output.display(),
        report.files,
        report.bytes
    );
    Ok(())
}

fn print_report(report: &DownloadReport) -> bool {
    println!("    完成: {} 张图片", report.files.len());
    if report.failures.is_empty() {
        return true;
    }
    println!("    失败: {} 项", report.failures.len());
    for failure in &report.failures {
        eprintln!(
            "      [{}] {}: {}",
            failure.index, failure.file_name, failure.error
        );
    }
    false
}

fn run_search(client: &JmClient, keyword: &str, args: &Options) -> jmcomic::Result<bool> {
    let mut query = SearchQuery::new(keyword)
        .page(args.page)
        .order_by(&args.order)
        .time(&args.time);
    if let Some(year) = args.year {
        query = query.year_month(year, args.month);
    }
    let page = client.search_with(&query)?;
    print_search_page(&page);
    Ok(true)
}

fn print_search_page(page: &SearchPage) {
    println!(
        "共 {} 个结果 | 第 {}/{} 页 | 本页 {} 个",
        page.total,
        page.page,
        page.page_count().max(page.page as usize),
        page.len()
    );
    for (index, item) in page.items.iter().enumerate() {
        println!("{:>3}. [{}] {}", index + 1, item.id, one_line(&item.name));
        if !item.author.is_empty() {
            print!("     作者: {}", one_line(&item.author));
        }
        if let Some(category) = &item.category {
            print!("  分类: {category}");
        }
        if let Some(sub) = &item.sub_category {
            print!(" / {sub}");
        }
        if !item.tags.is_empty() {
            print!("  标签: {}", item.tags.join(", "));
        }
        println!();
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Parsed, String> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse_args(&args)
    }

    #[test]
    fn bare_id_is_shorthand_for_download() {
        match parse(&["123456"]).unwrap() {
            Parsed::Run(_, Command::Download { ids, chapter }) => {
                assert_eq!(ids, vec!["123456"]);
                assert!(!chapter);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn default_output_is_the_current_directory() {
        match parse(&["123"]).unwrap() {
            Parsed::Run(options, Command::Download { .. }) => {
                assert_eq!(options.output, PathBuf::from("."));
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn shorthand_accepts_jm_forms_and_global_options() {
        for id in [
            "JM123456",
            "123456jm",
            "123456JM",
            "https://x.test/album/123456",
        ] {
            match parse(&["--no-decode", "-j", "2", id, "-o", "out"]).unwrap() {
                Parsed::Run(options, Command::Download { ids, .. }) => {
                    assert!(options.no_decode);
                    assert_eq!(options.threads, 2);
                    assert_eq!(options.output, PathBuf::from("out"));
                    assert_eq!(ids, vec![id]);
                }
                other => panic!("unexpected parse: {other:?}"),
            }
        }
    }

    #[test]
    fn value_options_before_the_id_are_skipped() {
        match parse(&[
            "-o",
            "out",
            "--timeout",
            "5",
            "--proxy",
            "http://127.0.0.1:7890",
            "123",
        ])
        .unwrap()
        {
            Parsed::Run(options, Command::Download { ids, .. }) => {
                assert_eq!(options.output, PathBuf::from("out"));
                assert_eq!(options.timeout, 5);
                assert_eq!(ids, vec!["123"]);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn explicit_commands_parse() {
        match parse(&["photo", "123", "456"]).unwrap() {
            Parsed::Run(_, Command::Download { ids, chapter }) => {
                assert!(chapter);
                assert_eq!(ids, vec!["123", "456"]);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        match parse(&["search", "foo", "--page", "2", "--year", "2025"]).unwrap() {
            Parsed::Run(options, Command::Search { keyword }) => {
                assert_eq!(keyword, "foo");
                assert_eq!(options.page, 2);
                assert_eq!(options.year, Some(2025));
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        match parse(&["info", "JM123"]).unwrap() {
            Parsed::Run(_, Command::Info { id }) => assert_eq!(id, "JM123"),
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["download"]).is_err());
        assert!(parse(&["search"]).is_err());
        assert!(parse(&["search", "a", "b"]).is_err());
        assert!(parse(&["123", "--page", "0"]).is_err());
        assert!(parse(&["123", "--month", "2"]).is_err());
        assert!(parse(&["123", "--unknown"]).is_err());
        assert!(parse(&["123", "--flat"]).is_ok());
        assert!(parse(&["info"]).is_err());
        assert!(parse(&["info", "1", "2"]).is_err());
    }

    #[test]
    fn packaging_options_and_pack_command_parse() {
        match parse(&["123", "--pack", "zip", "--password", "pw"]).unwrap() {
            Parsed::Run(options, Command::Download { ids, .. }) => {
                assert_eq!(ids, vec!["123"]);
                assert_eq!(options.pack, Some(PackFormat::Zip));
                assert_eq!(options.password.as_deref(), Some("pw"));
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        match parse(&["pack", "./dir", "--format", "pdf", "--archive", "out.pdf"]).unwrap() {
            Parsed::Run(options, Command::Pack { inputs }) => {
                assert_eq!(options.pack, Some(PackFormat::Pdf));
                assert_eq!(options.archive, Some(PathBuf::from("out.pdf")));
                assert_eq!(inputs, vec![PathBuf::from("./dir")]);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn packaging_usage_errors() {
        assert!(parse(&["pack", "./dir"]).is_err());
        assert!(parse(&["pack", "./dir", "--pack", "rar"]).is_err());
        assert!(parse(&[
            "123",
            "--pack",
            "zip",
            "--password",
            "pw",
            "--archive",
            "a.zip"
        ])
        .is_ok());
        assert!(parse(&["1", "2", "--pack", "zip", "--archive", "a.zip"]).is_err());
        assert!(parse(&["search", "foo", "--pack", "zip"]).is_err());
        assert!(parse(&["info", "123", "--pack", "zip"]).is_err());
        assert!(parse(&["123", "--password", "pw"]).is_err());
        assert!(parse(&["123", "--archive", "a.zip"]).is_err());
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert!(matches!(parse(&["--help"]), Ok(Parsed::Help)));
        assert!(matches!(parse(&["photo", "-h"]), Ok(Parsed::Help)));
        assert!(matches!(parse(&["-V"]), Ok(Parsed::Version)));
    }
}
