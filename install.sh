#!/bin/sh
set -e

# ============ 项目配置（不同项目只改这里） ============
APP_NAME="jmcomic"
GITHUB_REPO="nasyt233/jmcomic"
GITHUB_API="https://api.github.com/repos/${GITHUB_REPO}/releases/latest"
GITHUB_DL="https://github.com/${GITHUB_REPO}/releases/download"
GH_PROXY_DL="https://gh-proxy.com/${GITHUB_DL}"
GH_PROXY_NET_DL="https://ghproxy.net/${GITHUB_DL}"
TAG_PREFIX="${APP_NAME}-"
# ====================================================

RED=$(printf '\033[0;31m')
GREEN=$(printf '\033[0;32m')
YELLOW=$(printf '\033[1;33m')
CYAN=$(printf '\033[0;36m')
NC=$(printf '\033[0m')

info() { printf '%s[%s]%s %s\n' "$CYAN" "$APP_NAME" "$NC" "$*"; }
ok()   { printf '%s[%s]%s %s\n' "$GREEN" "$APP_NAME" "$NC" "$*"; }
warn() { printf '%s[%s]%s %s\n' "$YELLOW" "$APP_NAME" "$NC" "$*" >&2; }
err()  { printf '%s[%s]%s %s\n' "$RED" "$APP_NAME" "$NC" "$*" >&2; }

command -v curl >/dev/null 2>&1 || { err "缺少 curl"; exit 1; }

detect_platform() {
    OS_RAW=$(uname -s 2>/dev/null || echo unknown)
    ARCH_RAW=$(uname -m 2>/dev/null || echo unknown)
    case "$OS_RAW" in
        Linux*)               OS=linux ;;
        Darwin*)              OS=macos ;;
        MINGW*|MSYS*|CYGWIN*) OS=win   ;;
        *) err "不支持的系统: $OS_RAW"; exit 1 ;;
    esac
    case "$ARCH_RAW" in
        x86_64|amd64)  ARCH=amd64 ;;
        aarch64|arm64) ARCH=arm64 ;;
        *) err "不支持的架构: $ARCH_RAW"; exit 1 ;;
    esac
    if [ -n "$PREFIX" ] && [ -d "$PREFIX" ]; then
        # Native Termux uses a bionic/Android build so system DNS works.
        OS=termux
        ARCH=arm64
    fi
    [ "$OS" = "win" ] && EXT=".exe" || EXT=""
}

fetch_json() {
    url="$1"
    if command -v curl >/dev/null 2>&1; then
        curl -sL --connect-timeout 10 --max-time 20 "$url" 2>/dev/null && return 0
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- --timeout=20 --tries=1 "$url" 2>/dev/null && return 0
    fi
    return 1
}

extract_release_asset() {
    asset_name="$1"
    awk -v wanted="$asset_name" '
        function quoted(line) {
            pos = index(line, "\"" wanted "\"")
            if (pos > 0) return line
            return ""
        }
        !asset_done && index($0, "\"name\"") && quoted($0) != "" { found=1 }
        found && index($0, "\"browser_download_url\"") {
            line=$0
            sub(/^.*"browser_download_url"[[:space:]]*:[[:space:]]*"/, "", line)
            sub(/".*$/, "", line)
            print line
            asset_done=1
            exit
        }
        found && index($0, "\"name\"") && quoted($0) == "" { found=0 }
    '
}

main() {
    detect_platform
    info "检测到平台: ${OS}-${ARCH}${EXT}"

    info "正在获取最新版本信息..."
    release_json=$(fetch_json "$GITHUB_API") || true
    tag_name=$(printf '%s\n' "$release_json" | grep -o '"tag_name"[: ]*"[^"]*"' | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/')
    if [ -n "$tag_name" ]; then
        version="${tag_name#$TAG_PREFIX}"
        [ "$version" = "$tag_name" ] && version="$tag_name"
        bin_name="${APP_NAME}-${version}-${OS}-${ARCH}${EXT}"
    else
        version="unknown"
        tag_name="$TAG_PREFIX$version"
        bin_name="${APP_NAME}-$version-${OS}-${ARCH}${EXT}"
    fi
    if [ "$version" != "unknown" ]; then
        info "最新版本: $tag_name"
    else
        warn "获取最新版本失败，尝试下载最新发布资产"
    fi

    asset_url=$(printf '%s\n' "$release_json" | extract_release_asset "$bin_name")
    if [ -n "$asset_url" ]; then
        github_dl="$asset_url"
    else
        github_dl="${GITHUB_DL}/${tag_name}/${bin_name}"
    fi

    if [ -n "$PREFIX" ] && [ -d "$PREFIX/bin" ]; then
        bin_dir="$PREFIX/bin"
    elif [ -w /usr/local/bin ]; then
        bin_dir="/usr/local/bin"
    elif command -v sudo >/dev/null 2>&1; then
        bin_dir="/usr/local/bin"
        need_sudo=1
    else
        bin_dir="$HOME/.local/bin"
        mkdir -p "$bin_dir"
    fi
    target="$bin_dir/$APP_NAME"

    info "安装到: $target"

    tmp=$(mktemp 2>/dev/null || echo "/tmp/${APP_NAME}.$$")
    trap 'rm -f "$tmp" 2>/dev/null || true' EXIT INT TERM

    downloaded=0
    # GitHub direct first; if it times out or fails, try GitHub mirrors.
    # Set JMC_GITHUB_ONLY=1 to skip mirrors.
    set -- "${github_dl}"
    if [ -z "${JMC_GITHUB_ONLY:-}" ]; then
        set -- "$@" "${GH_PROXY_DL}/${tag_name}/${bin_name}" "${GH_PROXY_NET_DL}/${tag_name}/${bin_name}"
    fi
    for url in "$@"; do
        [ -n "$url" ] || continue
        info "下载: $url"
        if curl --progress-bar --connect-timeout 15 --speed-time 20 --speed-limit 1024 --retry 2 --retry-delay 1 -f -L --max-time 300 -o "$tmp" "$url"; then
            downloaded=1
            break
        fi
        warn "下载源失败: $url"
        [ -z "${JMC_GITHUB_ONLY:-}" ] && warn "尝试下一个 GitHub 镜像"
    done

    if [ "$downloaded" -ne 1 ]; then
        err "所有下载源均失败"
        err "请手动下载: https://github.com/${GITHUB_REPO}/releases"
        exit 1
    fi

    [ -s "$tmp" ] || { err "下载文件为空"; exit 1; }
    chmod +x "$tmp"

    if [ "$need_sudo" = "1" ] && [ ! -w "$bin_dir" ]; then
        sudo mv "$tmp" "$target"
    else
        mv "$tmp" "$target"
    fi

    ok "$APP_NAME 已安装: $target (v$version)"
    trap - EXIT INT TERM

    case ":$PATH:" in
        *":$bin_dir:"*) ;;
        *) warn "$bin_dir 不在 PATH 中，请加入 ~/.bashrc 或 ~/.zshrc" ;;
    esac

    info "运行 '$APP_NAME' 启动"
}

main "$@"
