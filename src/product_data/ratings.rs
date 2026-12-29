//! A product fetch already includes the first Russian comments. Reuse those
//! on the product page until the player changes one of the reader filters.
use super::{api_response, library, number, plain, rows, service_path, text, Review};
use crate::reviews::{self as reader, Query, Review as Comment};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn review(summary: &Value) -> Option<Review> {
    let total = number(&summary["total_reviews"]).filter(|&n| n > 0)?;
    let negative = number(&summary["total_negative"]);
    let positive =
        number(&summary["total_positive"]).or_else(|| (negative == Some(total)).then_some(0))?;
    if positive > total || negative.is_some_and(|n| n != total - positive) {
        return None;
    }
    Some(Review {
        total,
        positive,
        label: plain(&summary["review_score_desc"]),
        rating: 100. * positive as f64 / total as f64,
    })
}

fn request(app: u32, language: &str, page_size: usize) -> Value {
    json!({"appid":app,"languages":[language],"display_language":"russian",
        "num_per_page":page_size,"purchase_type":1,"filter":0,"day_range":0})
}

pub(super) fn reviews(app: u32, recent: bool) -> Option<Review> {
    let mut query = request(app, "all", 1);
    if recent {
        // day_range only changes the helpfulness sort. Explicit date limits change totals.
        let end = library::now();
        query["date_range_start"] = json!(end.saturating_sub(30 * 86400));
        query["date_range_end"] = json!(end);
    }
    let data = api_response(&service_path("IUserReviewsService/GetAppReviews", &query))?;
    review(&data["query_summary"])
}

pub(super) fn comment(row: &Value) -> Option<Comment> {
    // Keep spoiler-heavy and link-only posts out of the automatic preview.
    let raw = text(&row["review"]);
    if raw.contains("[spoiler") || raw.contains("[url") {
        return None;
    }
    let mut comment = reader::review(Query::default(), row)?;
    if comment.text.chars().nth(19).is_none() {
        return None;
    }
    // The product cache only needs review IDs for expand/collapse, never profile IDs.
    comment.author = None;
    Some(comment)
}

fn comments(data: &Value) -> Vec<Comment> {
    let mut seen = HashSet::new();
    rows(&data["reviews"])
        .take(6)
        .filter_map(comment)
        .filter(|row| seen.insert(row.id))
        .take(3)
        .collect()
}

pub(super) fn localized_reviews(app: u32) -> (Option<Review>, Vec<Comment>) {
    let query = request(app, "russian", 6);
    let Some(data) = api_response(&service_path("IUserReviewsService/GetAppReviews", &query))
    else {
        return Default::default();
    };
    (review(&data["query_summary"]), comments(&data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consistent_negative_totals_include_unanimous_votes() {
        let low = review(&json!({"total_reviews":"7","total_negative":"7"})).unwrap();
        assert_eq!((low.positive, low.rating), (0, 0.));
        assert!(
            review(&json!({"total_reviews":7,"total_positive":4,"total_negative":7})).is_none()
        );
    }

    #[test]
    fn previews_keep_distinct_russian_text_without_profile_data() {
        let entry = |id, language| {
            json!({"recommendationid":id,"language":language,
            "timestamp_created":1_700_000_000,"voted_up":false,
            "review":"Прошёл дважды и могу рекомендовать только сюжет.",
            "author":{"steamid":"76561197960265739"}})
        };
        let rows = comments(&json!({"reviews":[entry(1,"english"),entry(2,"russian"),
            entry(2,"russian"),entry(3,"russian"),entry(4,"russian"),entry(5,"russian")]}));
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [2, 3, 4]);
        assert!(rows.iter().all(|r| r.author.is_none() && !r.recommended));
    }
}
