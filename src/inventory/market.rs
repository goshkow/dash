//! Public Steam listings. No account IDs, asset IDs, cookies or wallet balances
//! are sent. The cache belongs to one open inventory, never to the process.
use crate::{
    accounts::{profiles::currency_code, Steam},
    native,
};
use dash_cm::econ::Item;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const LIMIT: usize = 8192;
const FRESH: Duration = Duration::from_secs(300);

#[derive(Clone, PartialEq, Eq)]
struct Region {
    country: Option<String>,
    currency: i32,
    iso: &'static str,
}

impl Region {
    fn new(country: Option<String>, wallet: Option<i32>) -> Option<Self> {
        let country = country.map(|v| v.to_ascii_uppercase());
        if country.as_ref().is_some_and(|v| {
            v.len() != 2
                || !v.bytes().all(|b| b.is_ascii_uppercase())
                || matches!(v.as_str(), "XX" | "ZZ")
        }) {
            return None;
        }
        // A newly connected account may not have a wallet yet. Do not silently
        // fall back to the primary account, the Windows locale or USD.
        let local = match country.as_deref().unwrap_or_default() {
            "US" => Some(1),
            "GB" => Some(2),
            "DE" | "AT" | "FR" | "IT" | "ES" | "FI" | "BE" | "PT" | "IE" | "NL" | "EE" | "LT"
            | "LV" | "GR" | "SK" | "SI" | "HR" | "LU" | "MT" | "CY" => Some(3),
            "CH" => Some(4),
            "RU" => Some(5),
            "PL" => Some(6),
            "BR" => Some(7),
            "JP" => Some(8),
            "UA" => Some(18),
            "CA" => Some(20),
            "AU" => Some(21),
            "IN" => Some(24),
            "KZ" => Some(37),
            _ => None,
        };
        let currency = wallet.or(local)?;
        if local.is_some_and(|n| n != currency) {
            return None;
        }
        Some(Self {
            country,
            currency,
            iso: currency_code(currency)?,
        })
    }

    fn owner(user: &Steam) -> Option<Self> {
        Self::new(user.snapshot()?.country, user.wallet_currency)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Key {
    app: u32,
    hash: String,
    region: Region,
}

// Use the very same encoded component in a URL path and a URL query. Form
// encoding uses '+' for spaces, which is a literal plus in a path segment.
fn component(hash: &str) -> String {
    url::form_urlencoded::byte_serialize(hash.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

pub(super) fn listing(app: u32, item: &Item) -> Option<String> {
    let hash = item.market_hash_name.as_deref()?;
    (item.marketable && app != 0).then(|| {
        format!(
            "https://steamcommunity.com/market/listings/{app}/{}",
            component(hash)
        )
    })
}

impl Key {
    pub(super) fn new(app: u32, item: &Item, user: &Steam) -> Option<Self> {
        if !item.marketable || app == 0 {
            return None;
        }
        Some(Self {
            app,
            hash: item.market_hash_name.clone()?,
            region: Region::owner(user)?,
        })
    }

    pub(super) fn matches(&self, user: &Steam) -> bool {
        Region::owner(user).as_ref() == Some(&self.region)
    }

    fn path(&self) -> String {
        let mut path = format!(
            "/market/priceoverview/?appid={}&currency={}&market_hash_name={}",
            self.app,
            self.region.currency,
            component(&self.hash)
        );
        if let Some(cc) = &self.region.country {
            path.push_str("&country=");
            path.push_str(cc);
        }
        path
    }

    pub(super) fn fetch(&self) -> Option<Quote> {
        let body = native::fetch_progress(
            "steamcommunity.com",
            &self.path(),
            false,
            Some(LIMIT + 1),
            |_| {},
        )?;
        parse(&body, self.region.iso)
    }
}

#[derive(Deserialize)]
pub(crate) struct Quote {
    success: bool,
    pub lowest_price: Option<String>,
    pub median_price: Option<String>,
    pub volume: Option<String>,
}

fn symbol(iso: &str, unit: &str) -> bool {
    unit == iso
        || matches!(
            (iso, unit),
            ("USD", "$" | "US$")
                | ("EUR", "€")
                | ("GBP", "£")
                | ("RUB", "руб." | "руб" | "₽")
                | ("UAH", "₴" | "грн." | "грн")
                | ("KZT", "₸" | "тг.")
                | ("PLN", "zł")
                | ("BRL", "R$")
                | ("JPY", "¥" | "￥")
                | ("CAD", "CDN$" | "C$")
                | ("AUD", "A$" | "AU$")
                | ("NZD", "NZ$")
                | ("INR", "₹")
                | ("NOK", "kr")
                | ("IDR", "Rp")
                | ("MYR", "RM")
                | ("PHP", "₱")
                | ("SGD", "S$")
                | ("THB", "฿")
                | ("VND", "₫")
                | ("KRW", "₩")
                | ("CNY", "¥" | "￥")
                | ("MXN", "Mex$")
                | ("CLP", "CLP$")
                | ("PEN", "S/.")
                | ("COP", "COL$")
                | ("ZAR", "R")
                | ("HKD", "HK$")
                | ("TWD", "NT$")
                | ("SAR", "SR")
                | ("ILS", "₪")
                | ("CRC", "₡")
                | ("UYU", "$U")
        )
}

fn grouped(value: &str) -> bool {
    let Some(sep) = value.chars().find(|c| !c.is_ascii_digit()) else {
        return !value.is_empty();
    };
    matches!(sep, ',' | '.' | ' ' | '\'' | '\u{a0}' | '\u{202f}')
        && value.split(sep).enumerate().all(|(i, part)| {
            (if i == 0 {
                (1..=3).contains(&part.len())
            } else {
                part.len() == 3
            }) && part.bytes().all(|b| b.is_ascii_digit())
        })
}

fn price(value: &str, iso: &str) -> bool {
    if value.len() > 40 || value.chars().any(char::is_control) {
        return false;
    }
    let digit = |c: char| c.is_ascii_digit();
    let (Some(first), Some(last)) = (value.find(digit), value.rfind(digit)) else {
        return false;
    };
    let number = &value[first..=last];
    let unit = match (value[..first].trim(), value[last + 1..].trim()) {
        (unit, "") | ("", unit) => unit,
        _ => return false,
    };
    symbol(iso, unit)
        && (grouped(number)
            || [',', '.'].into_iter().any(|marker| {
                number.rsplit_once(marker).is_some_and(|(whole, fraction)| {
                    grouped(whole)
                        && !whole.contains(marker)
                        && (1..=2).contains(&fraction.len())
                        && fraction.bytes().all(|b| b.is_ascii_digit())
                })
            }))
}

fn parse(body: &[u8], iso: &str) -> Option<Quote> {
    if body.len() > LIMIT {
        return None;
    }
    let mut quote: Quote = serde_json::from_slice(body).ok()?;
    if !quote.success
        || [&quote.lowest_price, &quote.median_price]
            .into_iter()
            .flatten()
            .any(|v| !price(v, iso))
    {
        return None;
    }
    if let Some(count) = &mut quote.volume {
        if count.len() > 20 || !grouped(count) {
            return None;
        }
        *count = count.replace(|c: char| !c.is_ascii_digit(), " ");
    }
    Some(quote)
}

#[cfg(any(test, feature = "previews"))]
pub(super) fn sample() -> Quote {
    parse(
        r#"{"success":true,"lowest_price":"3,28₴","median_price":"3,64₴","volume":"1,472"}"#
            .as_bytes(),
        "UAH",
    )
    .unwrap()
}

pub(crate) enum Status<'a> {
    UnknownRegion,
    Ready,
    Loading,
    Waiting,
    Failed,
    Loaded(&'a Quote),
}

#[derive(Default)]
pub(super) struct Cache {
    pending: Option<(u64, Key)>,
    rows: VecDeque<(Key, Instant, Option<Quote>)>,
}

impl Cache {
    fn get(&self, key: &Key) -> Status<'_> {
        if let Some((_, _, Some(quote))) = self
            .rows
            .iter()
            .find(|(k, time, _)| k == key && time.elapsed() < FRESH)
        {
            return Status::Loaded(quote);
        }
        if let Some((_, loading)) = &self.pending {
            return if loading == key {
                Status::Loading
            } else {
                Status::Waiting
            };
        }
        if self
            .rows
            .iter()
            .any(|(k, _, quote)| k == key && quote.is_none())
        {
            return Status::Failed;
        }
        Status::Ready
    }

    pub(super) fn begin(&mut self, ticket: u64, key: &Key) -> bool {
        if !matches!(self.get(key), Status::Ready | Status::Failed) {
            return false;
        }
        self.pending = Some((ticket, key.clone()));
        true
    }

    pub(super) fn finish(&mut self, ticket: u64, key: Key, result: Option<Quote>) {
        if !self
            .pending
            .as_ref()
            .is_some_and(|(t, k)| *t == ticket && k == &key)
        {
            return;
        }
        self.pending = None;
        self.rows
            .retain(|(k, time, _)| *k != key && time.elapsed() < FRESH);
        self.rows.push_front((key, Instant::now(), result));
        self.rows.truncate(32);
    }
}

impl super::State {
    pub(crate) fn market_status(&self, item: &Item, user: &Steam) -> Status<'_> {
        match Key::new(self.app, item, user) {
            Some(key) => self.market.get(&key),
            None => Status::UnknownRegion,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> Key {
        Key {
            app: 730,
            hash: "★ AK-47 | A + B & 50% / ?#X".into(),
            region: Region::new(Some("ua".into()), Some(18)).unwrap(),
        }
    }

    #[test]
    fn only_a_public_listing_and_an_anonymous_query_are_formed() {
        let key = key();
        let mut item = Item {
            name: "Перевод".into(),
            asset: 54892345,
            marketable: true,
            market_hash_name: Some(key.hash.clone()),
            ..Default::default()
        };
        let encoded = "%E2%98%85%20AK-47%20%7C%20A%20%2B%20B%20%26%2050%25%20%2F%20%3F%23X";
        assert_eq!(
            listing(key.app, &item).unwrap(),
            format!("https://steamcommunity.com/market/listings/730/{encoded}")
        );
        assert_eq!(key.path(), format!("/market/priceoverview/?appid=730&currency=18&market_hash_name={encoded}&country=UA"));
        item.marketable = false;
        assert!(listing(730, &item).is_none());
        item.marketable = true;
        item.market_hash_name = None;
        assert!(listing(730, &item).is_none());
    }

    #[test]
    fn only_a_matching_region_and_currency_can_supply_a_price() {
        assert_eq!(Region::new(Some("ua".into()), None).unwrap().iso, "UAH");
        assert_eq!(Region::new(None, Some(37)).unwrap().iso, "KZT");
        assert!(Region::new(None, None).is_none());
        assert!(Region::new(Some("US".into()), Some(5)).is_none());
        assert!(Region::new(Some("RU&x".into()), Some(5)).is_none());
        assert!(Region::new(None, Some(99)).is_none());
        for (iso, amount) in [
            ("UAH", "1 296₴"),
            ("UAH", "1 332,83₴"),
            ("RUB", "14,33 руб."),
            ("KZT", "80₸"),
            ("USD", "$0.17"),
            ("EUR", "1.023,89€"),
            ("GBP", "£1,099.70"),
        ] {
            assert!(price(amount, iso), "{amount}");
            assert!(!price(amount, "PLN"));
        }
    }

    #[test]
    fn partial_responses_are_useful_but_malformed_values_are_not_shown() {
        let quote = parse(
            br#"{"success":true,"lowest_price":"$0.11","volume":"78,895"}"#,
            "USD",
        )
        .unwrap();
        assert_eq!(quote.volume.as_deref(), Some("78 895"));
        assert!(quote.median_price.is_none());
        assert!(parse(br#"{"success":true}"#, "USD").is_some());
        for body in [
            r#"{"success":false,"lowest_price":"$0.11"}"#,
            r#"{"success":true,"median_price":"1,50€","lowest_price":"$2"}"#,
            r#"{"success":true,"volume":"1,2"}"#,
            r#"{"success":true,"lowest_price":"$2<script>"}"#,
            r#"{"success":true,"lowest_price":"$1...33"}"#,
            r#"{"success":true,"lowest_price":"$1\nUSD"}"#,
            r#"{"success":true,"volume":{}}"#,
            "login",
        ] {
            assert!(parse(body.as_bytes(), "USD").is_none(), "{body}");
        }
        assert!(parse(&vec![0; LIMIT + 1], "USD").is_none());
    }

    #[test]
    fn cache_deduplicates_retries_and_ignores_old_sessions() {
        let k = key();
        let mut cache = Cache::default();
        assert!(cache.begin(3, &k));
        assert!(!cache.begin(3, &k));
        cache.finish(2, k.clone(), Some(sample()));
        assert!(matches!(cache.get(&k), Status::Loading));
        cache.finish(3, k.clone(), None);
        assert!(matches!(cache.get(&k), Status::Failed));
        assert!(cache.begin(3, &k));
        cache.finish(3, k.clone(), Some(sample()));
        assert!(matches!(cache.get(&k), Status::Loaded(_)));
        assert!(!cache.begin(4, &k));
        for other in [
            Key { app: 753, ..key() },
            Key {
                hash: "Different".into(),
                ..key()
            },
            Key {
                region: Region::new(None, Some(1)).unwrap(),
                ..key()
            },
        ] {
            assert!(matches!(cache.get(&other), Status::Ready));
        }
        cache.rows[0].1 -= FRESH;
        assert!(cache.begin(4, &k));
    }
}
