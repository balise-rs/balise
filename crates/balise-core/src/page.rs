//! Page sizes: what a paginated route reads from its query string, within its limits.
//!
//! Pages hold `pagination.per_page` items by default and `pagination.max_per_page` at most;
//! a route that needs other limits declares them: `#[get("/exports", page(default = 500,
//! max = 5000))]`. A query of the ORM fills a [`Page`], which a handler returns.

use std::future::Future;

use crate::error::Error;
use crate::extract::{FieldError, Params, query_pairs, validation_failed};
use crate::handler::{FromRequest, Request};
use crate::input::Broken;

/// The query keys `PageParams` reads. `Query<T>` leaves them to it on a paginated route.
pub(crate) const KEYS: [&str; 3] = ["per_page", "cursor", "page"];

/// What a route declares with `page(default = …, max = …)`. Recorded by the route macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageDeclared {
    pub default: Option<u32>,
    pub max: Option<u32>,
}

/// A route's page sizes, once its declaration and the configuration are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageLimits {
    pub default: u32,
    pub max: u32,
}

/// Which page a client asks for, and how large: `?per_page=50&cursor=…`, or `?page=3` for
/// numbered pages. Read with `page: PageParams`, and passed to the query that pages.
#[doc(alias("pagination", "paginate", "cursor", "limit", "offset"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageParams {
    per_page: u32,
    cursor: Option<String>,
    page: Option<u32>,
}

impl PageParams {
    /// Items per page: what the client asked for, lowered to the route's maximum, or the
    /// route's default.
    pub fn per_page(&self) -> usize {
        self.per_page as usize
    }

    /// Items before this page, for numbered pagination: `(page - 1) × per_page`, and `0` for
    /// the first page or with a cursor. A list in memory: `.skip(page.offset()).take(page.per_page())`.
    pub fn offset(&self) -> usize {
        let before = self.page.map_or(0, |page| page.saturating_sub(1) as usize);
        before.saturating_mul(self.per_page())
    }

    /// Where the next page starts, for cursor pagination.
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    /// The page number from 1, for numbered pagination.
    pub fn page(&self) -> Option<u32> {
        self.page
    }

    fn read(query: &str, limits: PageLimits) -> Result<PageParams, Error> {
        let pairs = query_pairs(query);
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let mut errors = Vec::new();
        let mut number = |key: &str| -> Option<u32> {
            let text = get(key)?;
            match text.parse::<u32>() {
                Ok(0) => {
                    errors.push(FieldError::rule(key, crate::input::rules::at_least(1)));
                    None
                }
                Ok(n) => Some(n),
                Err(_) => {
                    let found = format!("`{text}`");
                    errors.push(FieldError::wrong_type(
                        key,
                        "a whole number from 1",
                        &found,
                        Params::new()
                            .text("expected", "integer")
                            .text("found", "text"),
                    ));
                    None
                }
            }
        };
        let per_page = number("per_page").map_or(limits.default, |n| n.min(limits.max));
        let page = number("page");
        let cursor = get("cursor")
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_string);
        if cursor.is_some() && page.is_some() {
            errors.push(FieldError::rule(
                "page",
                Broken::new(
                    "conflicts_with",
                    Params::new().text("other", "cursor"),
                    "cannot be sent with `cursor`",
                ),
            ));
        }
        match errors.is_empty() {
            true => Ok(PageParams {
                per_page,
                cursor,
                page,
            }),
            false => Err(validation_failed(errors)),
        }
    }
}

impl FromRequest for PageParams {
    fn from_request(request: &mut Request) -> impl Future<Output = Result<Self, Error>> + Send {
        // The route macro records every route that reads `PageParams`, so its limits are set.
        let limits = request.limits.page.unwrap_or_else(|| {
            let pagination = crate::config::Config::default().pagination;
            PageLimits {
                default: pagination.per_page,
                max: pagination.max_per_page,
            }
        });
        let value = PageParams::read(&request.query, limits);
        async move { value }
    }
}

/// One page of a list, as a handler returns it: `{ "items": […], "next_cursor": "…",
/// "prev_cursor": "…", "has_more": true, "total": null, "total_estimated": false }`. The
/// client asks for the next one with `?cursor=` and `next_cursor`, the one before with
/// `prev_cursor`. A query fills it with `.page(db, page)`, and `total` with
/// `.page(db, page).with_total()`, or `.with_estimated_total()` on a large table; `.map(f)`
/// turns a page of rows into a page of views. Pages with numbers are a [`NumberedPage`].
///
/// ```ignore
/// #[get("/shops")]
/// async fn list(db: Db, page: PageParams) -> Result<Page<ShopView>> {
///     let shops = Shop::query().page(db, page).await?;
///     Ok(shops.map(ShopView::from))
/// }
/// ```
#[doc(alias("paginated", "pagination", "cursor", "next_page", "list"))]
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// What `?cursor=` takes for the next page; `None` on the last one.
    pub next_cursor: Option<String>,
    /// What `?cursor=` takes for the page before; `None` on the first one.
    pub prev_cursor: Option<String>,
    /// Whether a page comes after this one.
    pub has_more: bool,
    /// How many items the whole list holds, with `.with_total()`; `None` otherwise.
    pub total: Option<u64>,
    /// Whether `total` is the database's estimate, with `.with_estimated_total()`.
    pub total_estimated: bool,
}

impl<T> Page<T> {
    /// The same page, each item converted: `.map(ShopView::from)`.
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            items: self.items.into_iter().map(f).collect(),
            next_cursor: self.next_cursor,
            prev_cursor: self.prev_cursor,
            has_more: self.has_more,
            total: self.total,
            total_estimated: self.total_estimated,
        }
    }
}

impl<T: crate::output::OutputValue> crate::output::Output for Page<T> {
    const LIST: bool = true;

    fn write_json(&self, out: &mut String) {
        use crate::output::write_field;
        out.push('{');
        write_field(out, true, "items", &self.items);
        write_field(out, false, "next_cursor", &self.next_cursor);
        write_field(out, false, "prev_cursor", &self.prev_cursor);
        write_field(out, false, "has_more", &self.has_more);
        write_field(out, false, "total", &self.total);
        write_field(out, false, "total_estimated", &self.total_estimated);
        out.push('}');
    }
}

/// One page of a list with page numbers, for screens that show them: `{ "items": […],
/// "page": 3, "per_page": 20, "total": 154, "total_pages": 8 }`. The client asks for a page
/// with `?page=`. A query fills it with `.page_numbered(db, page)`, which counts the rows;
/// `.map(f)` turns a page of rows into a page of views. A list read as it grows (a feed, an
/// infinite scroll) is a [`Page`], with a cursor.
#[doc(alias("offset", "page_number", "numbered", "total_pages", "paginator"))]
#[derive(Debug, Clone, PartialEq)]
pub struct NumberedPage<T> {
    pub items: Vec<T>,
    /// Its number, from 1.
    pub page: u32,
    pub per_page: u32,
    /// How many items the whole list holds.
    pub total: u64,
    /// How many pages hold them: `0` for an empty list.
    pub total_pages: u64,
}

impl<T> NumberedPage<T> {
    /// The same page, each item converted: `.map(ShopView::from)`.
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> NumberedPage<U> {
        NumberedPage {
            items: self.items.into_iter().map(f).collect(),
            page: self.page,
            per_page: self.per_page,
            total: self.total,
            total_pages: self.total_pages,
        }
    }
}

impl<T: crate::output::OutputValue> crate::output::Output for NumberedPage<T> {
    const LIST: bool = true;

    fn write_json(&self, out: &mut String) {
        use crate::output::write_field;
        out.push('{');
        write_field(out, true, "items", &self.items);
        write_field(out, false, "page", &self.page);
        write_field(out, false, "per_page", &self.per_page);
        write_field(out, false, "total", &self.total);
        write_field(out, false, "total_pages", &self.total_pages);
        out.push('}');
    }
}

impl PageParams {
    /// For tests: the parameters of `query`, with the default limits.
    #[doc(hidden)]
    pub fn from_query(query: &str) -> Result<PageParams, Error> {
        let pagination =
            crate::config::Config::defaults(crate::config::Environment::Test).pagination;
        PageParams::read(
            query,
            PageLimits {
                default: pagination.per_page,
                max: pagination.max_per_page,
            },
        )
    }
}

/// The `422` of a list paged one way asked for a page the other way: `?page=` on a list
/// with a cursor (`numbered` false), `?cursor=` on one with numbers.
#[doc(hidden)]
pub fn other_mode(numbered: bool) -> Error {
    let error = match numbered {
        true => FieldError::rule(
            "cursor",
            Broken::new(
                "wrong_page_mode",
                Params::new(),
                "is not taken by this list, which has page numbers: ask for a page with `page`",
            ),
        ),
        false => FieldError::rule(
            "page",
            Broken::new(
                "wrong_page_mode",
                Params::new(),
                "is not taken by this list, which pages with a cursor: ask for the next page with `cursor` and `next_cursor`",
            ),
        ),
    };
    validation_failed(vec![error])
}

/// The `422` of a cursor that is not one of this list: modified, or from another order.
#[doc(hidden)]
pub fn invalid_cursor() -> Error {
    validation_failed(vec![FieldError::rule(
        "cursor",
        Broken::new(
            "invalid_cursor",
            Params::new(),
            "is not a cursor of this list: start again from the first page, without `cursor`",
        ),
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: PageLimits = PageLimits {
        default: 20,
        max: 100,
    };

    #[test]
    fn page_sizes_follow_the_route_limits() {
        let params = PageParams::read("", LIMITS).unwrap();
        assert_eq!(
            (params.per_page(), params.cursor(), params.page()),
            (20, None, None)
        );
        let params = PageParams::read("per_page=500&cursor=abc", LIMITS).unwrap();
        assert_eq!((params.per_page(), params.cursor()), (100, Some("abc")));
        let params = PageParams::read("page=3", LIMITS).unwrap();
        assert_eq!((params.page(), params.offset()), (Some(3), 40));
        assert_eq!(PageParams::read("", LIMITS).unwrap().offset(), 0);
    }

    #[test]
    fn invalid_values_are_field_errors() {
        let error = PageParams::read("per_page=0&page=x", LIMITS).unwrap_err();
        assert_eq!(error.status(), 422);
        assert_eq!(error.message(), "Invalid fields: per_page, page");
        let error = PageParams::read("page=2&cursor=abc", LIMITS).unwrap_err();
        assert_eq!(error.message(), "Invalid fields: page");
    }
}
