//! Default domains, search constants and client options.

use std::time::Duration;

/// Mobile API host candidates. Hosts are tried by lowest failure count.
pub const API_DOMAINS: &[&str] = &[
    "https://www.cdnbtd.net",
    "https://www.cdnutc.club",
    "https://www.cdnutc.cc",
    "https://www.cdngwc.net",
    "https://www.cdngwc.club",
    "https://www.cdnutc.me",
];

/// Image CDN candidates (used as fallbacks and for downloads).
pub const IMAGE_DOMAINS: &[&str] = &[
    "https://cdn-msp.jmdanjonproxy.vip",
    "https://cdn-msp2.jmdanjonproxy.vip",
    "https://cdn-msp.jmdanjonproxy.xyz",
    "https://cdn-msp12.jmdanjonproxy.xyz",
    "https://cdn-msp.jmapiproxy3.cc",
    "https://cdn-msp2.jmapiproxy3.cc",
    "https://cdn-msp.jmapiproxy1.cc",
    "https://cdn-msp.jmapiproxy2.cc",
];

/// Search sorting parameters.
pub mod order {
    pub const LATEST: &str = "mr";
    pub const OLDEST: &str = "old";
    pub const VIEWS: &str = "mv";
    pub const PICTURES: &str = "mp";
    pub const LIKES: &str = "tf";
    pub const SCORE: &str = "tr";
    pub const COMMENTS: &str = "md";
}

/// Search time ranges.
pub mod time_range {
    pub const TODAY: &str = "t";
    pub const WEEK: &str = "w";
    pub const MONTH: &str = "m";
    pub const ALL: &str = "a";
}

/// Time window used by the popularity rankings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RankPeriod {
    /// Daily hot ranking (`mv_t`).
    #[default]
    Day,
    /// Weekly hot ranking (`mv_w`).
    Week,
    /// Monthly hot ranking (`mv_m`).
    Month,
    /// All-time hot ranking (`mv`).
    All,
}

impl RankPeriod {
    /// API value for the `t` parameter.
    pub fn time_range(self) -> &'static str {
        match self {
            Self::Day => time_range::TODAY,
            Self::Week => time_range::WEEK,
            Self::Month => time_range::MONTH,
            Self::All => time_range::ALL,
        }
    }

    /// Human-readable Chinese label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Day => "日热门",
            Self::Week => "周热门",
            Self::Month => "月热门",
            Self::All => "总热门",
        }
    }

    /// API sort code used by searches and rankings.
    pub fn order_by(self) -> &'static str {
        match self {
            Self::Day => "mv_t",
            Self::Week => "mv_w",
            Self::Month => "mv_m",
            Self::All => order::VIEWS,
        }
    }

    /// Parse `day` / `week` / `month` / `all` (also accepts Chinese labels and single letters).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "day" | "d" | "today" | "daily" | "t" | "日" | "日热门" | "日榜" => {
                Some(Self::Day)
            }
            "week" | "w" | "weekly" | "周" | "周热门" | "周榜" => Some(Self::Week),
            "month" | "m" | "monthly" | "月" | "月热门" | "月榜" => Some(Self::Month),
            "all" | "a" | "total" | "overall" | "总" | "总热门" | "总榜" => Some(Self::All),
            _ => None,
        }
    }
}

/// Category identifiers for category browsing (`"0"` means all).
pub mod category {
    pub const ALL: &str = "0";
    pub const DOUJIN: &str = "doujin";
    pub const SINGLE: &str = "single";
    pub const SHORT: &str = "short";
    pub const ANOTHER: &str = "another";
    pub const HANMAN: &str = "hanman";
    pub const MEIMAN: &str = "meiman";

    pub const SUB_CHINESE: &str = "chinese";
    pub const SUB_JAPANESE: &str = "japanese";
    pub const SUB_NO_MOSAIC: &str = "no_mosaic";
    pub const SUB_COLORING: &str = "coloring";
}

/// Builder-style configuration for [`crate::JmClient`].
///
/// ```
/// use jmcomic::JmOption;
/// use std::time::Duration;
///
/// let option = JmOption::api()
///     .with_retry_times(3)
///     .with_timeout(Duration::from_secs(20));
/// ```
#[derive(Debug, Clone)]
pub struct JmOption {
    /// API hosts. Values may be bare hosts or full URLs.
    pub domains: Vec<String>,
    /// Image CDN hosts. Values may be bare hosts or full URLs.
    pub image_domains: Vec<String>,
    /// How many times a failed request is retried on another host. `0` disables retries.
    pub retry_times: usize,
    /// Per-request timeout.
    pub timeout: Duration,
    /// Optional HTTP(S) proxy URL.
    pub proxy: Option<String>,
    /// Optional custom User-Agent.
    pub user_agent: Option<String>,
}

impl JmOption {
    /// Use the built-in API and image host lists.
    pub fn api() -> Self {
        Self {
            domains: API_DOMAINS.iter().map(|s| s.to_string()).collect(),
            image_domains: IMAGE_DOMAINS.iter().map(|s| s.to_string()).collect(),
            // Enough attempts to try every API host at least once and retry
            // after a short network drop.
            retry_times: 6,
            timeout: Duration::from_secs(30),
            proxy: None,
            user_agent: None,
        }
    }

    /// Replace the API host list. Bare hosts get an `https://` prefix.
    pub fn with_domains<I, S>(mut self, domains: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.domains = domains.into_iter().map(Into::into).collect();
        self
    }

    /// Replace the image CDN host list. Bare hosts get an `https://` prefix.
    pub fn with_image_domains<I, S>(mut self, domains: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.image_domains = domains.into_iter().map(Into::into).collect();
        self
    }

    /// Set the maximum number of retries per logical request.
    pub fn with_retry_times(mut self, retry_times: usize) -> Self {
        self.retry_times = retry_times;
        self
    }

    /// Set the per-request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Route all HTTP traffic through a proxy, e.g. `http://127.0.0.1:7890`.
    pub fn with_proxy(mut self, proxy: impl Into<String>) -> Self {
        self.proxy = Some(proxy.into());
        self
    }

    /// Override the User-Agent.
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }
}

impl Default for JmOption {
    fn default() -> Self {
        Self::api()
    }
}

/// Normalize a host to a URL without a trailing slash.
pub(crate) fn normalize_base(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_periods_map_to_api_codes_and_labels() {
        assert_eq!(RankPeriod::parse("day"), Some(RankPeriod::Day));
        assert_eq!(RankPeriod::parse("周"), Some(RankPeriod::Week));
        assert_eq!(RankPeriod::parse("MONTHLY"), Some(RankPeriod::Month));
        assert_eq!(RankPeriod::parse("all"), Some(RankPeriod::All));
        assert_eq!(RankPeriod::parse("year"), None);
        assert_eq!(RankPeriod::Day.order_by(), "mv_t");
        assert_eq!(RankPeriod::Week.order_by(), "mv_w");
        assert_eq!(RankPeriod::Month.order_by(), "mv_m");
        assert_eq!(RankPeriod::All.order_by(), "mv");
        assert_eq!(RankPeriod::Week.time_range(), "w");
        assert_eq!(RankPeriod::Month.label(), "月热门");
    }
}
