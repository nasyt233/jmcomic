//! Search query builder.

use crate::config::{order, time_range};

/// Parameters for a search request.
///
/// ```
/// use jmcomic::SearchQuery;
///
/// let query = SearchQuery::new("keyword")
///     .page(2)
///     .order_by(jmcomic::order::LIKES)
///     .time(jmcomic::time_range::MONTH);
/// ```
#[derive(Debug, Clone)]
pub struct SearchQuery {
    /// Search keywords (may also be a JM id; the site then redirects to the album).
    pub query: String,
    /// 1-based page number.
    pub page: u32,
    /// `main_tag` web parameter (0 = all).
    pub main_tag: i32,
    /// Sort order, see [`crate::order`].
    pub order_by: String,
    /// Time range, see [`crate::time_range`].
    pub time: String,
    /// Filter year (enables the year/month filter).
    pub year: Option<i32>,
    /// Filter month (only effective when `year` is set).
    pub month: Option<u8>,
}

impl SearchQuery {
    /// Create a query with defaults: page 1, latest first, all time.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            page: 1,
            main_tag: 0,
            order_by: order::LATEST.to_string(),
            time: time_range::ALL.to_string(),
            year: None,
            month: None,
        }
    }

    /// Set the 1-based page number.
    pub fn page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    /// Set the sort order (see [`crate::order`]).
    pub fn order_by(mut self, value: impl Into<String>) -> Self {
        self.order_by = value.into();
        self
    }

    /// Set the time range (see [`crate::time_range`]).
    pub fn time(mut self, value: impl Into<String>) -> Self {
        self.time = value.into();
        self
    }

    /// Set `main_tag`.
    pub fn main_tag(mut self, value: i32) -> Self {
        self.main_tag = value;
        self
    }

    /// Filter by year (and optionally month).
    pub fn year_month(mut self, year: i32, month: Option<u8>) -> Self {
        self.year = Some(year);
        self.month = month;
        self
    }
}

impl Default for SearchQuery {
    fn default() -> Self {
        Self::new("")
    }
}
