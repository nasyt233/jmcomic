# jmcomic

A Rust library and terminal tool for JMComic: search, download, image decoding, and ZIP/PDF packaging.

[中文](#中文) | [English](#english)

仓库 / Repository: <https://github.com/nasyt233/jmcomic>

## 中文

`jmcomic` 是一个 Rust 客户端库，同时也是名为 `jmcomic` 的终端下载工具：支持搜索、下载本子/章节、还原图片，并把图片打包成 ZIP 或 PDF。

> 仅用于学习网络协议、个人备份和编程练习；请遵守当地法律法规及网站条款。

### 功能

- 移动端加密 API，自动签名、解密、Cookie 和域名故障切换
- 搜索、分类、最新更新、热门标签
- 下载整本或单章，默认直接输出 `<本子名>/图片`，不创建 `downloads` 或章节嵌套目录
- 下载前显示本子详细信息；`jmcomic info <ID>` 可单独查看
- 图片多线程并发（默认 16，可用 `-j` 调整）
- 下载时显示章节进度、速度、ETA 和失败数
- 还原竖条打乱图片（`scramble_id`，条数计算与 Python 版一致）
- 记住可用的图床并优先使用，减少超时等待
- 打包为 ZIP / PDF，可选密码（默认无密码）

### 安装

一键安装脚本（自动检测平台，从 GitHub / GitCode 下载最新发布版）：

```bash
curl -fsSL https://raw.githubusercontent.com/nasyt233/jmcomic/main/install.sh | sh
```

已发布到 crates.io，可以这样安装：

```bash
cargo install jmcomic
```

从源码安装：

```bash
cd /root/workspace/jmcomic
cargo install --path .
```

或从 GitHub 安装：

```bash
cargo install --git https://github.com/nasyt233/jmcomic
```

本机已链接到 `/usr/local/bin/jmcomic`，可直接运行 `jmcomic`。

Termux 原生环境请使用 Release 中的 `termux-arm64` 资产；`linux-arm64` 是静态 musl 版本，给 proot/Linux 使用，Termux 中可能无法解析域名。


### 命令行

直接跟本子 ID 即下载整本：

```bash
jmcomic 500000
jmcomic JM500000
jmcomic 500000jm
jmcomic "https://18comic.vip/album/500000"
jmcomic JM500000 -o ./downloads -j 16
```

ID 支持纯数字、`JM` 前缀、`jm` 后缀、`#ID`、本子/章节链接，以及文本中的 `JM500000` / `500000jm`。

默认输出：

```text
./<本子名>/00001.webp
./<本子名>/00002.webp
```

多章节本子会把图片放在同一个本子文件夹中，并用 `001_`、`002_` 等章节序号作为文件名前缀，避免重名。`photo` 命令默认输出到 `<章节名>/`。用 `-o` 可以改变输出根目录。

```bash
# 查看本子详细信息
jmcomic info 500000
jmcomic info 500000jm

# 单章
jmcomic photo 500001

# 搜索
jmcomic search 关键词 --page 2 --order tf --time m

# 下载后打包；--format 是 --pack 的别名
jmcomic 500000 --pack zip
jmcomic 500000 --pack pdf --password 1234
jmcomic 500000 --pack zip --archive 500000.zip

# 打包已有图片或目录（递归查找图片）
jmcomic pack "./本子名" --pack zip
jmcomic pack "./本子名" --pack pdf --archive 500000.pdf --password 1234
```

常用选项：

| 选项 | 说明 |
| --- | --- |
| `-o, --output <DIR>` | 输出根目录，默认当前目录 |
| `-j, --threads <N>` | 每章图片并发数，1-64，默认 16 |
| `--no-decode` | 不还原图片，保存站点原始打乱图 |
| `--overwrite` | 覆盖已有图片 |
| `--domain <HOST>` | 指定 API 域名，可重复 |
| `--timeout <SECS>` / `--retries <N>` | 超时与重试次数 |
| `--proxy <URL>` / `--user-agent <UA>` | 代理与 User-Agent |
| `--pack <zip\|pdf>` | 打包格式 |
| `--password <PWD>` | 打包密码，默认无 |
| `--archive <FILE>` | 归档输出文件 |

搜索选项：`--page`、`--order`、`--time`、`--year`、`--month`。

打包默认位置：下载时 `<output>/<ID>.zip|pdf`；`pack` 命令默认输出到当前目录。ZIP 密码使用 AES-256，PDF 密码使用 AES-128。

### 库用法

```rust
use jmcomic::{DownloadOptions, JmClient, SearchQuery};

fn main() -> jmcomic::Result<()> {
    let client = JmClient::api()?;

    let page = client.search_with(&SearchQuery::new("关键词").page(1))?;
    for item in page.iter() {
        println!("{} {}", item.id, item.name);
    }

    let album = client.album("500000")?;
    let report = client.download_album_detail(&album, &DownloadOptions::default())?;
    println!("{} 张完成，{} 项失败", report.files.len(), report.failures.len());
    Ok(())
}
```

进度回调可使用 `download_album_detail_with_progress` / `download_photo_detail_with_progress`。

### 构建与测试

```bash
cargo test
cargo build --release
```

release 启用了 `opt-level = "z"`、LTO、`panic = "abort"` 和 strip。

## English

`jmcomic` is a Rust client library and a terminal download tool named `jmcomic`. It searches JMComic, downloads albums/chapters, restores scrambled images, and packs images into ZIP or PDF files.

> For protocol study, personal backup, and programming practice only. Follow your local laws and the site's terms.

### Features

- Encrypted mobile API with request signing, response decryption, cookies, and host fallback
- Search, categories, latest updates, and hot tags
- Album/chapter downloads, by default straight into `<album name>/images` (no `downloads` or nested chapter directories)
- Shows album details before downloading; `jmcomic info <ID>` prints them on demand
- Parallel image requests (default 16, tunable with `-j`)
- Live chapter progress, download speed, ETA, and failure count
- Strip descrambling using `scramble_id`, matching the Python implementation
- Remembers and prioritizes a working image host to avoid timeout delays
- ZIP/PDF packaging with an optional password (no password by default)

### Install

One-line install script (auto-detects platform, downloads latest release from GitHub / GitCode):

```bash
curl -fsSL https://raw.githubusercontent.com/nasyt233/jmcomic/main/install.sh | sh
```

Published on crates.io:

```bash
cargo install jmcomic
```

From source:

```bash
cd /root/workspace/jmcomic
cargo install --path .
```

Or from GitHub:

```bash
cargo install --git https://github.com/nasyt233/jmcomic
```

On this machine the binary is linked at `/usr/local/bin/jmcomic`.

On native Termux, use the `termux-arm64` release asset. `linux-arm64` is a static musl build for proot/Linux and may fail to resolve DNS inside Termux.

### CLI

A bare album ID downloads the whole album:

```bash
jmcomic 500000
jmcomic JM500000
jmcomic 500000jm
jmcomic "https://18comic.vip/album/500000"
jmcomic JM500000 -o ./downloads -j 16
```

IDs may be plain digits, `JM`-prefixed, `jm`-suffixed, `#ID`, album/chapter URLs, or text containing `JM500000` / `500000jm`.

Default output:

```text
./<album name>/00001.webp
./<album name>/00002.webp
```

Multi-chapter albums share one album folder and prefix page names with `001_`, `002_`, etc. The `photo` command uses `<chapter name>/` by default. Use `-o` to change the output root.

```bash
# Show album details
jmcomic info 500000
jmcomic info 500000jm

# One chapter
jmcomic photo 500001

# Search
jmcomic search keyword --page 2 --order tf --time m

# Package after download; --format is an alias of --pack
jmcomic 500000 --pack zip
jmcomic 500000 --pack pdf --password 1234
jmcomic 500000 --pack zip --archive 500000.zip

# Package existing images or a directory (recursive)
jmcomic pack "./本子名" --pack zip
jmcomic pack "./本子名" --pack pdf --archive 500000.pdf --password 1234
```

Key options:

| Option | Description |
| --- | --- |
| `-o, --output <DIR>` | Output root directory, default current directory |
| `-j, --threads <N>` | Parallel image requests per chapter, 1-64, default 16 |
| `--no-decode` | Keep the site's original scrambled images |
| `--overwrite` | Overwrite existing images |
| `--domain <HOST>` | Override API hosts (repeatable) |
| `--timeout <SECS>` / `--retries <N>` | Request timeout and retry count |
| `--proxy <URL>` / `--user-agent <UA>` | Proxy and User-Agent |
| `--pack <zip\|pdf>` | Archive format |
| `--password <PWD>` | Archive password, default none |
| `--archive <FILE>` | Archive output path |

Search options: `--page`, `--order`, `--time`, `--year`, `--month`.

Default archive paths: `<output>/<ID>.zip|pdf` for downloads, current directory for `pack`. ZIP uses AES-256 passwords; PDF uses AES-128.

### Library

```rust
use jmcomic::{DownloadOptions, JmClient, SearchQuery};

fn main() -> jmcomic::Result<()> {
    let client = JmClient::api()?;

    let page = client.search_with(&SearchQuery::new("keyword").page(1))?;
    for item in page.iter() {
        println!("{} {}", item.id, item.name);
    }

    let album = client.album("500000")?;
    let report = client.download_album_detail(&album, &DownloadOptions::default())?;
    println!("{} files, {} failures", report.files.len(), report.failures.len());
    Ok(())
}
```

Use `download_album_detail_with_progress` / `download_photo_detail_with_progress` for progress callbacks.

### Build and test

```bash
cargo test
cargo build --release
```

The release profile uses `opt-level = "z"`, LTO, `panic = "abort"`, and strip.

## 参考 / Reference

- Python 版 / Python version: <https://github.com/hect0x7/JMComic-Crawler-Python>
