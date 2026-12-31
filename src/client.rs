//! The main client: encrypted mobile API, search and image downloads.

use crate::config::{
    category, normalize_base, order, time_range, JmOption, RankPeriod, API_DOMAINS, IMAGE_DOMAINS,
};
use crate::crypto::{
    decrypt_api_json, token_and_tokenparam, APP_TOKEN_SECRET, APP_TOKEN_SECRET_2, APP_VERSION,
};
use crate::entity::{AlbumDetail, PhotoDetail, SearchPage};
use crate::error::{Error, Result};
use crate::parser::api as api_parser;
use crate::query::SearchQuery;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const APP_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 9; V1938CT Build/PQ3A.190705.11211812; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/91.0.4472.114 Safari/537.36";

struct Inner {
    option: JmOption,
    http: ureq::Agent,
    domains: RwLock<Vec<String>>,
    image_domains: RwLock<Vec<String>>,
    api_image_host: RwLock<Option<String>>,
    preferred_image_host: RwLock<Option<String>>,
    failures: Mutex<HashMap<String, usize>>,
    image_failures: Mutex<HashMap<String, usize>>,
    cookies: Mutex<BTreeMap<String, String>>,
    initialized: AtomicBool,
    init_attempt: Mutex<Option<Instant>>,
}

/// A JMComic client (cheap to clone, safe to share between threads).
#[derive(Clone)]
pub struct JmClient {
    inner: Arc<Inner>,
}

impl fmt::Debug for JmClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JmClient")
            .field("domains", &self.inner.domains.read().unwrap())
            .finish()
    }
}

fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn normalize_list(values: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if value.trim().is_empty() {
            continue;
        }
        let base = normalize_base(value);
        if !out.contains(&base) {
            out.push(base);
        }
    }
    out
}

fn json_i64(value: &serde_json::Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.parse::<i64>().ok()))
}

fn extract_scramble_id(html: &str) -> Option<String> {
    let marker = "var scramble_id = ";
    let start = html.find(marker)? + marker.len();
    let digits: String = html[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

fn random_below(limit: usize) -> usize {
    if limit <= 1 {
        return 0;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    (nanos % limit as u128) as usize
}

impl JmClient {
    /// Create a client.
    ///
    /// No network request is made here. The first API call lazily performs
    /// `/setting` to obtain the session cookie and current image host. If that
    /// request fails because the network is temporarily unavailable, the
    /// client remains usable and retries later instead of failing at startup.
    pub fn new(mut option: JmOption) -> Result<Self> {
        let mut domains = normalize_list(&option.domains);
        if domains.is_empty() {
            domains = API_DOMAINS.iter().map(|s| normalize_base(s)).collect();
        }
        let mut image_domains = normalize_list(&option.image_domains);
        if image_domains.is_empty() {
            image_domains = IMAGE_DOMAINS.iter().map(|s| normalize_base(s)).collect();
        }
        option.domains = domains.clone();
        option.image_domains = image_domains.clone();

        let mut builder = ureq::AgentBuilder::new()
            .timeout(option.timeout)
            .redirects(10);
        if let Some(proxy) = &option.proxy {
            builder =
                builder.proxy(ureq::Proxy::new(proxy).map_err(|err| Error::Http(err.to_string()))?);
        }
        let http = builder.build();

        let client = Self {
            inner: Arc::new(Inner {
                option,
                http,
                domains: RwLock::new(domains),
                image_domains: RwLock::new(image_domains),
                api_image_host: RwLock::new(None),
                preferred_image_host: RwLock::new(None),
                failures: Mutex::new(HashMap::new()),
                image_failures: Mutex::new(HashMap::new()),
                cookies: Mutex::new(BTreeMap::new()),
                initialized: AtomicBool::new(false),
                init_attempt: Mutex::new(None),
            }),
        };
        Ok(client)
    }

    /// Create a client using the default API configuration.
    pub fn api() -> Result<Self> {
        Self::new(JmOption::api())
    }

    /// The effective option (domains normalized, image hosts populated).
    pub fn option(&self) -> &JmOption {
        &self.inner.option
    }

    fn retry_times(&self) -> usize {
        self.inner.option.retry_times
    }

    fn user_agent(&self) -> String {
        self.inner
            .option
            .user_agent
            .clone()
            .unwrap_or_else(|| APP_USER_AGENT.to_string())
    }

    fn build_url(&self, base: &str, path: &str, params: &[(&str, String)]) -> Result<String> {
        let mut url = url::Url::parse(&format!("{}{}", base.trim_end_matches('/'), path))?;
        if !params.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        Ok(url.to_string())
    }

    fn ordered_domains(&self, image: bool) -> Vec<String> {
        let (list, failures) = if image {
            let mut merged: Vec<String> = Vec::new();
            if let Some(host) = self.inner.api_image_host.read().unwrap().clone() {
                merged.push(host);
            }
            for domain in self.inner.image_domains.read().unwrap().iter() {
                if !merged.contains(domain) {
                    merged.push(domain.clone());
                }
            }
            (merged, self.inner.image_failures.lock().unwrap().clone())
        } else {
            (
                self.inner.domains.read().unwrap().clone(),
                self.inner.failures.lock().unwrap().clone(),
            )
        };
        let mut list = list;
        list.sort_by_key(|domain| failures.get(domain).copied().unwrap_or(0));
        list
    }

    fn record_failure(&self, domain: &str, image: bool) {
        let mut failures = if image {
            self.inner.image_failures.lock().unwrap()
        } else {
            self.inner.failures.lock().unwrap()
        };
        *failures.entry(domain.to_string()).or_insert(0) += 1;
    }

    pub(crate) fn current_image_host(&self) -> String {
        if let Some(host) = self.inner.api_image_host.read().unwrap().clone() {
            return host;
        }
        self.inner
            .image_domains
            .read()
            .unwrap()
            .first()
            .cloned()
            .unwrap_or_else(|| normalize_base(IMAGE_DOMAINS[0]))
    }

    fn cookie_header(&self) -> Option<String> {
        let cookies = self.inner.cookies.lock().unwrap();
        if cookies.is_empty() {
            None
        } else {
            Some(
                cookies
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        }
    }

    fn capture_cookies(&self, response: &ureq::Response) {
        let mut cookies = self.inner.cookies.lock().unwrap();
        for raw in response.all("set-cookie") {
            let Some(pair) = raw.split(';').next() else {
                continue;
            };
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if !name.is_empty() {
                cookies.insert(name.to_string(), value.trim().to_string());
            }
        }
    }

    fn app_headers(&self, ts: i64, secret: &str) -> Vec<(String, String)> {
        let (token, tokenparam) = token_and_tokenparam(ts, APP_VERSION, secret);
        let mut headers = vec![
            ("User-Agent".to_string(), self.user_agent()),
            (
                "Accept".to_string(),
                "application/json, text/plain, */*".to_string(),
            ),
            (
                "Accept-Language".to_string(),
                "zh-CN,zh;q=0.9,en;q=0.8".to_string(),
            ),
            ("token".to_string(), token),
            ("tokenparam".to_string(), tokenparam),
        ];
        if let Some(cookie) = self.cookie_header() {
            headers.push(("Cookie".to_string(), cookie));
        }
        headers
    }

    fn image_headers(&self) -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_string(), self.user_agent()),
            (
                "Accept".to_string(),
                "image/avif,image/webp,image/apng,image/*,*/*;q=0.8".to_string(),
            ),
            (
                "X-Requested-With".to_string(),
                "com.JMComic3.app".to_string(),
            ),
            (
                "Referer".to_string(),
                self.inner
                    .domains
                    .read()
                    .unwrap()
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "https://www.cdnutc.club".to_string()),
            ),
        ]
    }

    /// Send a GET request. HTTP error statuses are returned as `Ok(response)`
    /// so callers can inspect the body; transport errors become `Error::Http`.
    fn http_get(&self, url: &str, headers: &[(String, String)]) -> Result<ureq::Response> {
        let mut request = self.inner.http.get(url);
        for (name, value) in headers {
            request = request.set(name, value);
        }
        match request.call() {
            Ok(response) => Ok(response),
            Err(ureq::Error::Status(_, response)) => Ok(response),
            Err(ureq::Error::Transport(err)) => Err(Error::Http(err.to_string())),
        }
    }

    fn response_text(response: ureq::Response) -> Result<String> {
        response
            .into_string()
            .map_err(|err| Error::Http(err.to_string()))
    }

    fn api_error_message(&self, obj: &serde_json::Value, ts: i64, raw: &str) -> String {
        if let Some(msg) = obj
            .get("errorMsg")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return msg.to_string();
        }
        if let Some(data) = obj.get("data").and_then(|v| v.as_str()) {
            if !data.is_empty() && data.is_ascii() {
                if let Ok(value) = decrypt_api_json(data, ts) {
                    if let Some(msg) = value
                        .get("msg")
                        .or_else(|| value.get("errorMsg"))
                        .and_then(|v| v.as_str())
                    {
                        if !msg.is_empty() {
                            return msg.to_string();
                        }
                    }
                }
            } else if !data.is_empty() {
                return data.to_string();
            }
        }
        let trimmed: String = raw.chars().take(200).collect();
        if trimmed.is_empty() {
            "empty API response".to_string()
        } else {
            trimmed
        }
    }

    fn auth_error(&self, text: &str, ts: i64) -> Error {
        if let Ok(obj) = serde_json::from_str::<serde_json::Value>(text) {
            return Error::AuthRequired(self.api_error_message(&obj, ts, text));
        }
        Error::AuthRequired("not logged in or session expired".into())
    }

    fn api_payload(&self, obj: &serde_json::Value, ts: i64) -> Result<serde_json::Value> {
        let Some(data) = obj.get("data") else {
            return Ok(serde_json::Value::Null);
        };
        match data {
            serde_json::Value::String(s) if s.is_empty() => Ok(serde_json::Value::Null),
            serde_json::Value::String(s) if s.is_ascii() => decrypt_api_json(s, ts),
            other => Ok(other.clone()),
        }
    }

    /// Make sure `/setting` has succeeded at least once.
    ///
    /// `/setting` only supplies a cookie and the preferred image host. It is
    /// safe to continue API calls without it, so initialization is best-effort
    /// and retried with a small cooldown after a failure.
    fn ensure_initialized(&self) {
        if self.inner.initialized.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut last_attempt) = self.inner.init_attempt.lock() else {
            return;
        };
        if last_attempt
            .map(|instant| instant.elapsed() < Duration::from_secs(5))
            .unwrap_or(false)
        {
            return;
        }
        *last_attempt = Some(Instant::now());
        if self.api_init().is_ok() {
            self.inner.initialized.store(true, Ordering::Release);
        }
    }

    /// One logical API GET with host rotation and decryption.
    fn api_json(&self, path: &str, params: &[(&str, String)]) -> Result<serde_json::Value> {
        self.ensure_initialized();
        self.api_json_raw(path, params)
    }

    fn retry_pause(attempt: usize) {
        let millis = (80u64 * (attempt as u64 + 1)).min(800);
        std::thread::sleep(Duration::from_millis(millis));
    }

    /// An API GET without lazy initialization (used by `/setting` itself).
    fn api_json_raw(&self, path: &str, params: &[(&str, String)]) -> Result<serde_json::Value> {
        let ts = now_ts();
        let mut last_error: Option<Error> = None;

        for _attempt in 0..=self.retry_times() {
            let Some(domain) = self.ordered_domains(false).into_iter().next() else {
                break;
            };
            let url = match self.build_url(&domain, path, params) {
                Ok(url) => url,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };
            let headers = self.app_headers(ts, APP_TOKEN_SECRET);
            let response = match self.http_get(&url, &headers) {
                Ok(response) => response,
                Err(err) => {
                    self.record_failure(&domain, false);
                    last_error = Some(err);
                    if _attempt < self.retry_times() {
                        Self::retry_pause(_attempt);
                    }
                    continue;
                }
            };
            let status = response.status();
            self.capture_cookies(&response);
            let text = match Self::response_text(response) {
                Ok(text) => text,
                Err(err) => {
                    self.record_failure(&domain, false);
                    last_error = Some(err);
                    if _attempt < self.retry_times() {
                        Self::retry_pause(_attempt);
                    }
                    continue;
                }
            };

            if status == 401 {
                return Err(self.auth_error(&text, ts));
            }
            if status != 200 {
                self.record_failure(&domain, false);
                last_error = Some(Error::Api {
                    code: status as i64,
                    message: format!("unexpected HTTP status from {path}"),
                });
                if _attempt < self.retry_times() {
                    Self::retry_pause(_attempt);
                }
                continue;
            }

            let obj: serde_json::Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => {
                    self.record_failure(&domain, false);
                    last_error = Some(Error::Parse(format!("API JSON: {err}")));
                    if _attempt < self.retry_times() {
                        Self::retry_pause(_attempt);
                    }
                    continue;
                }
            };
            let code = obj.get("code").and_then(json_i64).unwrap_or(-1);
            if code == 401 {
                return Err(self.auth_error(&text, ts));
            }
            if code != 200 {
                if code >= 500 {
                    self.record_failure(&domain, false);
                    last_error = Some(Error::Api {
                        code,
                        message: self.api_error_message(&obj, ts, &text),
                    });
                    if _attempt < self.retry_times() {
                        Self::retry_pause(_attempt);
                    }
                    continue;
                }
                return Err(Error::Api {
                    code,
                    message: self.api_error_message(&obj, ts, &text),
                });
            }
            match self.api_payload(&obj, ts) {
                Ok(value) => return Ok(value),
                Err(err) => {
                    self.record_failure(&domain, false);
                    last_error = Some(err);
                    continue;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| Error::Api {
            code: -1,
            message: "all API hosts failed".into(),
        }))
    }

    /// Fetch the unencrypted HTML returned by `/chapter_view_template`.
    fn api_raw_html(&self, path: &str, params: &[(&str, String)]) -> Result<String> {
        let ts = now_ts();
        let mut last_error: Option<Error> = None;
        for _attempt in 0..=self.retry_times() {
            let Some(domain) = self.ordered_domains(false).into_iter().next() else {
                break;
            };
            let url = self.build_url(&domain, path, params)?;
            let headers = self.app_headers(ts, APP_TOKEN_SECRET_2);
            let response = match self.http_get(&url, &headers) {
                Ok(response) => response,
                Err(err) => {
                    self.record_failure(&domain, false);
                    last_error = Some(err);
                    continue;
                }
            };
            let status = response.status();
            self.capture_cookies(&response);
            if status == 200 {
                match Self::response_text(response) {
                    Ok(text) if !text.is_empty() => return Ok(text),
                    Ok(_) => {
                        self.record_failure(&domain, false);
                        last_error = Some(Error::Parse("empty scramble response".into()));
                    }
                    Err(err) => {
                        self.record_failure(&domain, false);
                        last_error = Some(err);
                    }
                }
            } else {
                self.record_failure(&domain, false);
                last_error = Some(Error::Api {
                    code: status as i64,
                    message: format!("unexpected HTTP status from {path}"),
                });
            }
        }
        Err(last_error.unwrap_or_else(|| Error::Api {
            code: -1,
            message: "all API hosts failed".into(),
        }))
    }

    fn api_init(&self) -> Result<()> {
        let value = self.api_json_raw("/setting", &[])?;
        if let Some(host) = value.get("img_host").and_then(|v| v.as_str()) {
            if !host.trim().is_empty() {
                let host = host.trim().trim_end_matches('/').to_string();
                *self.inner.api_image_host.write().unwrap() = Some(host);
            }
        }
        Ok(())
    }

    /// Fetch an album (book/series) by id, `JM...` string or URL.
    pub fn album(&self, album_id: impl ToString) -> Result<AlbumDetail> {
        let id = crate::id::parse_id(album_id)?;
        let album = self.api_album_once(&id)?;
        if !album.series_id.is_empty() && album.series_id != "0" && album.series_id != id {
            return self.api_album_once(&album.series_id);
        }
        Ok(album)
    }

    fn api_album_once(&self, id: &str) -> Result<AlbumDetail> {
        let value = self.api_json("/album", &[("id", id.to_string())])?;
        api_parser::parse_api_album(&value)
    }

    /// Fetch a chapter with its album and scramble id.
    pub fn photo(&self, photo_id: impl ToString) -> Result<PhotoDetail> {
        self.photo_with_options(photo_id, true, true)
    }

    /// Fetch a chapter and choose whether to also fetch its album and scramble id.
    pub fn photo_with_options(
        &self,
        photo_id: impl ToString,
        fetch_album: bool,
        fetch_scramble_id: bool,
    ) -> Result<PhotoDetail> {
        let id = crate::id::parse_id(photo_id)?;
        let value = self.api_json("/chapter", &[("id", id)])?;
        let mut photo = api_parser::parse_api_photo(&value)?;

        if fetch_scramble_id {
            photo.scramble_id = Some(self.fetch_scramble_id(&photo.photo_id)?);
        }
        if fetch_album {
            let album = self.album(photo.album_id())?;
            if photo.tags.is_empty() {
                photo.tags = album.tags.clone();
            }
            photo.from_album = Some(Box::new(album));
        }
        photo.image_domain = Some(self.current_image_host());
        Ok(photo)
    }

    pub(crate) fn fetch_scramble_id(&self, photo_id: &str) -> Result<String> {
        let params = vec![
            ("id", photo_id.to_string()),
            ("mode", "vertical".to_string()),
            ("page", "0".to_string()),
            ("app_img_shunt", "1".to_string()),
            ("express", "off".to_string()),
            ("v", now_ts().to_string()),
        ];
        let html = self.api_raw_html("/chapter_view_template", &params)?;
        Ok(extract_scramble_id(&html).unwrap_or_else(|| "220980".to_string()))
    }

    /// Search using the default ordering. Use [`JmClient::search_with`] for filters.
    pub fn search(&self, search_query: &str, page: u32) -> Result<SearchPage> {
        if page == 0 {
            return Err(Error::InvalidInput("page must be >= 1".into()));
        }
        self.search_with(&SearchQuery::new(search_query).page(page))
    }

    /// Search with a full set of parameters.
    pub fn search_with(&self, query: &SearchQuery) -> Result<SearchPage> {
        if query.page == 0 {
            return Err(Error::InvalidInput("page must be >= 1".into()));
        }
        let mut params = vec![
            ("main_tag", query.main_tag.to_string()),
            ("search_query", query.query.clone()),
            ("page", query.page.to_string()),
            ("o", query.order_by.clone()),
            ("t", query.time.clone()),
        ];
        if let Some(year) = query.year {
            params.push(("y", year.to_string()));
            if let Some(month) = query.month {
                params.push(("m", month.to_string()));
            }
        }
        let value = self.api_json("/search", &params)?;
        if let Some(redirect) = value
            .get("redirect_aid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let album = self.album(redirect)?;
            return Ok(SearchPage::from_single_album(&album, query.page));
        }
        api_parser::parse_api_search(&value, query.page)
    }

    /// Category browsing (mobile `/categories/filter`).
    pub fn categories_filter(
        &self,
        page: u32,
        time: &str,
        category: &str,
        order_by: &str,
        sub_category: Option<&str>,
    ) -> Result<SearchPage> {
        if page == 0 {
            return Err(Error::InvalidInput("page must be >= 1".into()));
        }
        let mut cat = category.to_string();
        if let Some(sub) = sub_category {
            if !sub.is_empty() && !cat.is_empty() && cat != "0" {
                cat = format!("{cat}_{sub}");
            }
        }
        let order = if time == time_range::ALL {
            order_by.to_string()
        } else {
            format!("{order_by}_{time}")
        };
        let params = vec![
            ("page", page.to_string()),
            ("order", String::new()),
            ("c", cat),
            ("o", order),
        ];
        let value = self.api_json("/categories/filter", &params)?;
        api_parser::parse_api_search(&value, page)
    }

    /// Latest updates.
    pub fn latest(&self, page: u32) -> Result<SearchPage> {
        if page == 0 {
            return Err(Error::InvalidInput("page must be >= 1".into()));
        }
        let value = self.api_json("/latest", &[("page", (page - 1).to_string())])?;
        api_parser::parse_api_list(&value, page)
    }

    /// Popularity ranking for a day, week, month or all time.
    ///
    /// This uses the mobile category filter with sort `mv_t` / `mv_w` /
    /// `mv_m` / `mv`, matching the Python client's `day_ranking` helpers.
    pub fn ranking(&self, page: u32, period: RankPeriod) -> Result<SearchPage> {
        self.categories_filter(page, period.time_range(), category::ALL, order::VIEWS, None)
    }

    /// Hot recommendations for a day/week/month/all-time period.
    ///
    /// Alias of [`JmClient::ranking`], matching the terminal command.
    pub fn recommend(&self, page: u32, period: RankPeriod) -> Result<SearchPage> {
        self.ranking(page, period)
    }

    /// Daily hot ranking.
    pub fn daily_ranking(&self, page: u32) -> Result<SearchPage> {
        self.ranking(page, RankPeriod::Day)
    }

    /// Weekly hot ranking.
    pub fn weekly_ranking(&self, page: u32) -> Result<SearchPage> {
        self.ranking(page, RankPeriod::Week)
    }

    /// Monthly hot ranking.
    pub fn monthly_ranking(&self, page: u32) -> Result<SearchPage> {
        self.ranking(page, RankPeriod::Month)
    }

    /// All-time hot ranking.
    pub fn all_time_ranking(&self, page: u32) -> Result<SearchPage> {
        self.ranking(page, RankPeriod::All)
    }

    /// Search albums carrying a tag (the API matches the tag name as a keyword).
    pub fn search_tag(&self, tag: &str, page: u32) -> Result<SearchPage> {
        self.search(tag, page)
    }

    /// Random recommendation feed (`/random_recommend`).
    ///
    /// Use [`JmClient::random_album`] when you want one concrete album. The
    /// hot recommendation list is [`JmClient::recommend`].
    pub fn random_recommend(&self) -> Result<SearchPage> {
        let value = self.api_json("/random_recommend", &[])?;
        api_parser::parse_api_list(&value, 1)
    }

    /// Pick one recommended album at random and return its full details.
    pub fn random_album(&self) -> Result<AlbumDetail> {
        let page = self.random_recommend()?;
        if page.items.is_empty() {
            return Err(Error::NotFound("random recommendation".into()));
        }
        let index = random_below(page.items.len());
        self.album(&page.items[index].id)
    }

    /// Pick a random album from a search query, including tag searches.
    ///
    /// The page is chosen from the full result set, so a tag with hundreds of
    /// albums is sampled more evenly than just using the first page.
    pub fn random_album_in(&self, query: &SearchQuery) -> Result<AlbumDetail> {
        let first = self.search_with(&query.clone().page(1))?;
        if first.items.is_empty() {
            return Err(Error::NotFound("search result".into()));
        }
        let page_count = first.page_count().max(1) as u32;
        let page = 1 + random_below(page_count as usize) as u32;
        let selected = if page == 1 {
            first
        } else {
            let page = self.search_with(&query.clone().page(page))?;
            if page.items.is_empty() {
                self.search_with(&query.clone().page(1))?
            } else {
                page
            }
        };
        let index = random_below(selected.items.len());
        self.album(&selected.items[index].id)
    }

    /// Related albums shown on an album detail page.
    pub fn related(&self, album_id: impl ToString) -> Result<Vec<crate::entity::RelatedAlbum>> {
        Ok(self.album(album_id)?.related)
    }

    /// Hot search tags.
    pub fn hot_tags(&self) -> Result<Vec<String>> {
        let value = self.api_json("/hot_tags", &[])?;
        match value {
            serde_json::Value::Array(items) => Ok(items
                .iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect()),
            _ => Err(Error::Parse("hot_tags response is not an array".into())),
        }
    }

    /// Download arbitrary image bytes, rotating image CDN hosts for JM media URLs.
    pub fn get_image(&self, image_url: &str) -> Result<Vec<u8>> {
        let parsed = url::Url::parse(image_url)?;
        let path = parsed.path().to_string();
        let is_media = path.starts_with("/media/");
        let query = parsed.query().map(str::to_string);

        let mut candidates: Vec<String> = Vec::new();
        if is_media {
            // Follow the upstream client: prefer the freshest host returned
            // by `/setting`, then the URL's own host, then configured CDNs.
            // A host that worked recently stays at the front.
            if let Some(preferred) = self.inner.preferred_image_host.read().unwrap().clone() {
                candidates.push(preferred);
            }
            if let Some(host) = self.inner.api_image_host.read().unwrap().clone() {
                if !candidates.contains(&host) {
                    candidates.push(host);
                }
            }
            if let Some(host) = parsed.host_str() {
                let original = format!("{}://{}", parsed.scheme(), host);
                if !candidates.contains(&original) {
                    candidates.push(original);
                }
            }
            for domain in self.inner.image_domains.read().unwrap().iter() {
                if !candidates.contains(domain) {
                    candidates.push(domain.clone());
                }
            }
            let failures = self.inner.image_failures.lock().unwrap().clone();
            candidates.sort_by_key(|domain| failures.get(domain).copied().unwrap_or(0));
        } else {
            candidates.push(image_url.to_string());
        }

        let mut last_error: Option<Error> = None;
        for _attempt in 0..=self.retry_times() {
            let Some(candidate) = candidates
                .iter()
                .min_by_key(|domain| {
                    self.inner
                        .image_failures
                        .lock()
                        .unwrap()
                        .get(*domain)
                        .copied()
                        .unwrap_or(0)
                })
                .cloned()
            else {
                break;
            };
            let url = if is_media {
                match query.as_deref() {
                    Some(q) if !q.is_empty() => format!("{candidate}{path}?{q}"),
                    _ => format!("{candidate}{path}"),
                }
            } else {
                candidate.clone()
            };
            let response = match self.http_get(&url, &self.image_headers()) {
                Ok(response) => response,
                Err(err) => {
                    if is_media {
                        self.record_failure(&candidate, true);
                        *self.inner.preferred_image_host.write().unwrap() = None;
                    }
                    last_error = Some(err);
                    continue;
                }
            };
            let status = response.status();
            if status != 200 {
                if is_media {
                    self.record_failure(&candidate, true);
                    let mut preferred = self.inner.preferred_image_host.write().unwrap();
                    if preferred.as_deref() == Some(candidate.as_str()) {
                        *preferred = None;
                    }
                }
                last_error = Some(Error::Image(format!(
                    "image request failed with HTTP {status}: {url}"
                )));
                continue;
            }
            let mut reader = response.into_reader();
            let mut bytes = Vec::new();
            match reader.read_to_end(&mut bytes) {
                Ok(_) if !bytes.is_empty() => {
                    if is_media {
                        *self.inner.preferred_image_host.write().unwrap() = Some(candidate.clone());
                    }
                    return Ok(bytes);
                }
                Ok(_) => {
                    if is_media {
                        self.record_failure(&candidate, true);
                        let mut preferred = self.inner.preferred_image_host.write().unwrap();
                        if preferred.as_deref() == Some(candidate.as_str()) {
                            *preferred = None;
                        }
                    }
                    last_error = Some(Error::Image(format!(
                        "empty image response (wrong image host?): {url}"
                    )));
                }
                Err(err) => {
                    if is_media {
                        self.record_failure(&candidate, true);
                        *self.inner.preferred_image_host.write().unwrap() = None;
                    }
                    last_error = Some(Error::Http(err.to_string()));
                }
            }
        }
        Err(last_error.unwrap_or_else(|| Error::Image("all image hosts failed".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn construction_does_not_touch_the_network() {
        let option = JmOption::api()
            .with_domains(["http://127.0.0.1:1"])
            .with_timeout(Duration::from_millis(50));
        let client = JmClient::new(option).expect("client construction is offline");
        assert_eq!(client.option().domains, vec!["http://127.0.0.1:1"]);
        assert!(!client.inner.initialized.load(Ordering::Acquire));
    }
}
