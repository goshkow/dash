//! A single second attempt for short-lived storefront transport failures.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

fn public_store(host: &str, path: &str) -> bool {
    let route = path
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    match host {
        "api.steampowered.com" => matches!(
            route,
            "/IStoreQueryService/Query/v1"
                | "/IStoreBrowseService/GetItems/v1"
                | "/ISteamUserStats/GetNumberOfCurrentPlayers/v1"
                | "/IUserReviewsService/GetAppReviews/v1"
        ),
        "store.steampowered.com" => matches!(
            route,
            "/api/appdetails" | "/api/storesearch" | "/search/results"
        ),
        "store-site-backend-static.ak.epicgames.com" => route == "/storefrontLayout",
        _ => false,
    }
}

pub(super) fn transport(error: u32) -> bool {
    matches!(
        error,
        ERROR_WINHTTP_TIMEOUT
            | ERROR_WINHTTP_CONNECTION_ERROR
            | ERROR_WINHTTP_CANNOT_CONNECT
            | ERROR_WINHTTP_RESEND_REQUEST
            | ERROR_WINHTTP_NAME_NOT_RESOLVED
    )
}

pub(super) fn status(code: u32) -> bool {
    matches!(code, 408 | 502 | 504)
}

// Keep a large storefront refresh from doubling its load during an outage.
fn reserve(slot: &Mutex<Option<(Instant, u8)>>, now: Instant) -> bool {
    let Ok(mut budget) = slot.lock() else {
        return false;
    };
    let (start, remaining) = budget.get_or_insert((now, 4));
    if now.saturating_duration_since(*start) >= Duration::from_secs(10) {
        *start = now;
        *remaining = 4;
    }
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    true
}

pub(super) fn get<T>(
    host: &str,
    path: &str,
    auth: bool,
    mut once: impl FnMut(&mut bool) -> Option<T>,
) -> Option<T> {
    static BUDGET: Mutex<Option<(Instant, u8)>> = Mutex::new(None);
    let started = Instant::now();
    let mut temporary = false;
    let result = once(&mut temporary);
    if result.is_some()
        || !temporary
        || auth
        || !public_store(host, path)
        || started.elapsed() >= Duration::from_secs(8)
        || !reserve(&BUDGET, Instant::now())
    {
        return result;
    }
    std::thread::sleep(Duration::from_millis(180));
    once(&mut temporary)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_anonymous_epic_layout_can_retry() {
        let host = "store-site-backend-static.ak.epicgames.com";
        assert!(public_store(host, "/storefrontLayout?locale=ru&country=UA"));
        assert!(!public_store(host, "/storefrontLayout/other"));
        assert!(!public_store(
            host,
            "/freeGamesPromotions?locale=ru&country=UA"
        ));
        assert!(!public_store("store.epicgames.com", "/storefrontLayout"));
    }

    #[test]
    fn no_retries_for_private_calls_limits_or_invalid_certificates() {
        assert!(transport(ERROR_WINHTTP_CONNECTION_ERROR) && status(502));
        assert!(!transport(ERROR_WINHTTP_SECURE_FAILURE));
        for code in [301, 401, 403, 404, 429, 503] {
            assert!(!status(code));
        }
        let host = "api.steampowered.com";
        let path = "/IStoreBrowseService/GetItems/v1/?input_json=example";
        for (domain, route, private) in [
            (host, path, true),
            ("steamcommunity.com", path, false),
            ("store.steampowered.com", "/checkout/", false),
            (host, "/IStoreBrowseService/GetItems/v1/other", false),
        ] {
            let mut calls = 0;
            let _: Option<()> = get(domain, route, private, |failed| {
                calls += 1;
                *failed = true;
                None
            });
            assert_eq!(calls, 1);
        }
        let mut calls = 0;
        let result = get(host, path, false, |failed| {
            calls += 1;
            *failed = true;
            (calls > 1).then_some(42)
        });
        assert_eq!((calls, result), (2, Some(42)));
    }

    #[test]
    fn outage_budget_recovers_without_spinning() {
        let slots = Mutex::new(None);
        let now = Instant::now();
        for _ in 0..4 {
            assert!(reserve(&slots, now));
        }
        assert!(!reserve(&slots, now + Duration::from_secs(9)));
        assert!(reserve(&slots, now + Duration::from_secs(10)));
    }
}
