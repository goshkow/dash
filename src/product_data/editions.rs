//! One-time Steam purchase options. No cart requests or account state.
use super::{number, plain, rows, steam_amount, text, HashSet, Value, STORE};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edition {
    pub app: u32,
    pub country: String,
    pub package: u32,
    pub bundle: u32,
    pub title: String,
    pub price: String,
    pub original: Option<String>,
    pub discount: u8,
    pub expires: Option<u64>,
    /// A separate free package for a paid app. It grants no base-game rights in DASH.
    pub free_package: bool,
}

fn country(cc: &str) -> bool {
    cc.len() == 2 && cc.bytes().all(|b| b.is_ascii_lowercase()) && !matches!(cc, "xx" | "zz")
}

fn target(package: u32, bundle: u32) -> Option<(&'static str, u32)> {
    match (package, bundle) {
        (id, 0) if id != 0 && id != u32::MAX => Some(("sub", package)),
        (0, id) if id != 0 && id != u32::MAX => Some(("bundle", bundle)),
        _ => None,
    }
}

impl Edition {
    pub fn live(&self, now: u64) -> bool {
        self.expires.is_none_or(|end| now < end)
    }

    // Recheck the page, market and deadline at click time. Store-supplied names,
    // links and HTML are never interpolated into the destination.
    pub fn url(&self, app: u32, cc: &str, now: u64) -> Option<String> {
        if matches!(app, 0 | u32::MAX)
            || self.app != app
            || !country(&self.country)
            || !self.country.eq_ignore_ascii_case(cc)
            || !self.live(now)
        {
            return None;
        }
        let (kind, id) = target(self.package, self.bundle)?;
        Some(format!(
            "https://{STORE}/{kind}/{id}/?cc={}&l=russian",
            self.country
        ))
    }
}

fn id(v: &Value) -> Option<u32> {
    if v.is_null() {
        return Some(0);
    }
    u32::try_from(number(v)?).ok()
}

fn marker(label: &str) -> String {
    label
        .chars()
        .filter(|c| {
            !c.is_ascii_digit() && !c.is_whitespace() && !matches!(c, '.' | ',' | '\'' | '-')
        })
        .collect()
}

// StoreBrowse often provides only a formatted price. Check it against the
// currency and symbol in the regional appdetails response when available.
pub(super) fn amount(
    cc: &str,
    overview: &Value,
    unit: &str,
    cents: &Value,
    label: &str,
) -> Option<String> {
    let expected = text(&overview["currency"]);
    let symbol = marker(label);
    let reference = marker(text(&overview["final_formatted"]));
    if number(cents)? == 0
        || label.len() > 80
        || label.chars().any(char::is_control)
        || label.contains(['<', '>', '%'])
        || (!unit.is_empty() && !expected.is_empty() && unit != expected)
    {
        return None;
    }
    let unit = if unit.is_empty() { expected } else { unit };
    if !unit.is_empty() && (unit.len() != 3 || !unit.bytes().all(|b| b.is_ascii_uppercase())) {
        return None;
    }
    if cc == "us"
        && ((!unit.is_empty() && unit != "USD")
            || (!label.is_empty() && !matches!(symbol.as_str(), "$" | "US$" | "USD")))
    {
        return None;
    }
    if !label.is_empty() && !reference.is_empty() && symbol != reference && symbol != unit {
        return None;
    }
    steam_amount(cc, cents, unit, label).filter(|s| crate::product::paid_label(s))
}

fn browse_option(cc: &str, overview: &Value, option: &Value) -> Option<Edition> {
    if !option["recurrence_info"].is_null()
        || option["is_commercial_license"] == true
        || option["requires_shipping"] == true
        || option["is_free_to_keep"] == true
        || option["is_free_temporarily"] == true
    {
        return None;
    }
    let mut expires = None;
    for sale in rows(&option["active_discounts"]).chain(std::iter::once(option)) {
        if let Some(value) = sale.get("discount_end_date") {
            let end = number(value)?;
            expires = Some(expires.map_or(end, |old: u64| old.min(end)));
        }
    }
    if option["is_free_license"] == true {
        if id(&option["packageid"])? == 0
            || id(&option["bundleid"])? != 0
            || number(&option["final_price_in_cents"])? != 0
            || option
                .get("discount_pct")
                .is_some_and(|pct| number(pct) != Some(0))
            || option
                .get("original_price_in_cents")
                .is_some_and(|old| number(old) != Some(0))
            || !option["free_to_keep_ends"].is_null()
            || rows(&option["active_discounts"]).next().is_some()
        {
            return None;
        }
        return Some(Edition {
            title: plain(&option["purchase_option_name"]),
            price: "Бесплатно".into(),
            free_package: true,
            expires,
            ..Default::default()
        });
    }
    let cost = |field: &str, formatted: &str| {
        amount(
            cc,
            overview,
            text(&option["currency_code"]),
            &option[field],
            text(&option[formatted]),
        )
    };
    let price = cost("final_price_in_cents", "formatted_final_price")?;
    // For bundles Steam shows the total reduction against the individual items,
    // including the bundle's own additional reduction.
    let combined = option.get("combined_discount_pct");
    let pct = combined
        .or_else(|| option.get("discount_pct"))
        .or_else(|| option.get("bundle_discount_pct"));
    let mut discount = match pct {
        Some(v) => u8::try_from(number(v)?).ok()?,
        None => 0,
    };
    if discount >= 100 {
        return None;
    }
    if option["hide_discount_pct_for_compliance"] == true
        || option["price_cannot_be_displayed_as_discount"] == true
    {
        discount = 0;
    }
    let (old, formatted) = if combined.is_some()
        || option.get("discount_pct").is_none() && option.get("bundle_discount_pct").is_some()
    {
        (
            "price_before_bundle_discount",
            "formatted_price_before_bundle_discount",
        )
    } else {
        ("original_price_in_cents", "formatted_original_price")
    };
    let original = if discount > 0 && !option[old].is_null() {
        if number(&option[old])? <= number(&option["final_price_in_cents"])? {
            return None;
        }
        Some(cost(old, formatted)?)
    } else {
        None
    };
    Some(Edition {
        title: plain(&option["purchase_option_name"]),
        price,
        original,
        discount,
        expires,
        ..Default::default()
    })
}

fn package_option(cc: &str, overview: &Value, sub: &Value) -> Option<Edition> {
    if sub["is_free_license"] == true {
        return None;
    }
    // Split on the last separator because titles like "Game - Upgrade" are common.
    let (name, prices) = text(&sub["option_text"]).rsplit_once(" - ")?;
    let (old, current) = prices.split_once("</span>").unwrap_or(("", prices));
    let price = amount(
        cc,
        overview,
        "",
        &sub["price_in_cents_with_discount"],
        current.trim(),
    )?;
    let savings = text(&sub["percent_savings_text"]).trim_start_matches([':', ' ', '-']);
    let discount = if savings.is_empty() {
        u8::try_from(number(&sub["percent_savings"]).unwrap_or(0)).ok()?
    } else {
        savings.strip_suffix('%')?.parse::<u8>().ok()?
    };
    if discount >= 100 {
        return None;
    }
    let original = plain(&Value::from(old));
    Some(Edition {
        title: plain(&Value::from(name)),
        price,
        original: (discount > 0
            && crate::product::paid_label(&original)
            && marker(&original) == marker(current))
        .then_some(original),
        discount,
        ..Default::default()
    })
}

pub(super) fn collect(app: u32, game: &Value, browse: &Value, cc: &str, now: u64) -> Vec<Edition> {
    let cc = cc.to_ascii_lowercase();
    if matches!(app, 0 | u32::MAX) || !country(&cc) {
        return Vec::new();
    }
    let overview = &game["price_overview"];
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    let mut option = |row: &Value, from_browse: bool| {
        let package = id(&row["packageid"])?;
        let bundle = id(&row["bundleid"])?;
        // A rejected or expired StoreBrowse quote must not reappear via a
        // duplicate best_purchase_option or an undated appdetails package.
        if !seen.insert(target(package, bundle)?) {
            return None;
        }
        let edition = if from_browse {
            browse_option(&cc, overview, row)?
        } else {
            package_option(&cc, overview, row)?
        };
        // A free friend pass is distinct from a promotion for the base game.
        // Require Steam to identify a different, paid primary offer too.
        if edition.free_package {
            let main = &browse["best_purchase_option"];
            if browse["is_free"] == true
                || !browse["free_weekend"].is_null()
                || main["is_free_license"] == true
                || main["is_free_to_keep"] == true
                || number(&main["final_price_in_cents"])? == 0
                || target(id(&main["packageid"])?, id(&main["bundleid"])?)?
                    == target(package, bundle)?
            {
                return None;
            }
        }
        if edition.title.is_empty() || !edition.live(now) {
            return None;
        }
        Some(Edition {
            app,
            country: cc.clone(),
            package,
            bundle,
            ..edition
        })
    };
    if browse["appid"] == app
        && browse["visible"] == true
        && browse.get("success").is_none_or(|s| *s == 1)
        && browse.get("id").is_none_or(|id| *id == app)
    {
        let purchases = rows(&browse["purchase_options"])
            .chain(std::iter::once(&browse["best_purchase_option"]));
        result.extend(purchases.filter_map(|row| option(row, true)));
    }
    if game["steam_appid"] == app {
        for group in rows(&game["package_groups"]) {
            if group["is_recurring_subscription"] == true
                || group["is_recurring_subscription"] == "true"
            {
                continue;
            }
            result.extend(rows(&group["subs"]).filter_map(|sub| option(sub, false)));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bundle_uses_combined_discount_until_earliest_sale_end() {
        let item = json!({"appid":1091500,"visible":true,"purchase_options":[{
            "bundleid":32470,"purchase_option_name":"Cyberpunk 2077: Полное издание",
            "final_price_in_cents":"77000","formatted_final_price":"770,00₴",
            "original_price_in_cents":"193000","formatted_original_price":"1 930,00₴",
            "price_before_bundle_discount":"209800","formatted_price_before_bundle_discount":"2 098,00₴",
            "discount_pct":60,"bundle_discount_pct":8,"combined_discount_pct":63,
            "active_discounts":[{"discount_end_date":60},{"discount_end_date":50}]}]});
        let offers = collect(1091500, &Value::Null, &item, "UA", 49);
        assert_eq!(offers.len(), 1);
        let offer = &offers[0];
        assert_eq!(offer.original.as_deref(), Some("2098 ₴"));
        assert_eq!(offer.discount, 63);
        assert_eq!(
            offer.url(1091500, "ua", 49).as_deref(),
            Some("https://store.steampowered.com/bundle/32470/?cc=ua&l=russian")
        );
        assert!(offer.url(1091500, "ua", 50).is_none());
        assert!(offer.url(1091500, "us", 49).is_none());
        assert!(offer.url(42, "ua", 49).is_none());
        assert!(collect(1091500, &Value::Null, &item, "ua", 50).is_empty());
    }

    #[test]
    fn package_fallback_cannot_revive_expired_quotes_or_subscriptions() {
        let sub = json!({"packageid":19,"option_text":"Game - Upgrade - <span class=\"discount_original_price\">$20.00</span> $10.00",
            "price_in_cents_with_discount":1000,"percent_savings":0,"percent_savings_text":": -50%"});
        let game = json!({"steam_appid":42,"package_groups":[
            {"is_recurring_subscription":"true","subs":[{"packageid":20,"option_text":"Pass - $9","price_in_cents_with_discount":900}]},
            {"is_recurring_subscription":"false","subs":[sub]}]});
        let offers = collect(42, &game, &Value::Null, "us", 100);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].title, "Game - Upgrade");
        assert_eq!(offers[0].original.as_deref(), Some("$20.00"));
        assert_eq!(offers[0].discount, 50);
        let item = json!({"appid":42,"visible":true,"purchase_options":[
            {"packageid":19,"purchase_option_name":"Upgrade","final_price_in_cents":"1000",
             "formatted_final_price":"$10.00","active_discounts":[{"discount_end_date":99}]}]});
        assert!(collect(42, &game, &item, "us", 100).is_empty());
        assert!(collect(42, &game, &Value::Null, "ua", 100).is_empty());
    }

    #[test]
    fn invalid_targets_prices_and_foreign_markets_never_make_a_link() {
        let option = json!({"packageid":12,"purchase_option_name":"Game","final_price_in_cents":"999","formatted_final_price":"$9.99"});
        let mut item = json!({"appid":42,"visible":true,"best_purchase_option":option});
        let offers = collect(42, &Value::Null, &item, "us", 1);
        assert_eq!(offers.len(), 1);
        assert!(collect(42, &Value::Null, &item, "us&cc=de", 1).is_empty());
        assert!(collect(43, &Value::Null, &item, "us", 1).is_empty());
        for invalid in [
            json!({"packageid":0}),
            json!({"packageid":"1/other"}),
            json!({"packageid":u32::MAX}),
            json!({"bundleid":13}),
            json!({"currency_code":"EUR"}),
            json!({"formatted_final_price":"9,99 €"}),
            json!({"final_price_in_cents":0}),
            json!({"discount_pct":100}),
            json!({"recurrence_info":{}}),
            json!({"is_commercial_license":true}),
        ] {
            let mut row = option.clone();
            row.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            item["best_purchase_option"] = row;
            assert!(
                collect(42, &Value::Null, &item, "us", 1).is_empty(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn separate_pass_requires_a_paid_primary_and_explicit_zero_license() {
        let base = json!({"packageid":100,"purchase_option_name":"Game","final_price_in_cents":"3000","formatted_final_price":"$30.00"});
        let pass = json!({"packageid":101,"purchase_option_name":"Friend’s Pass","final_price_in_cents":"0","is_free_license":true});
        let collect_for = |base: &Value, pass: &Value| {
            collect(
                11,
                &Value::Null,
                &json!({"appid":11,"visible":true,"purchase_options":[base,pass],"best_purchase_option":base}),
                "us",
                10,
            )
        };
        let rows = collect_for(&base, &pass);
        assert_eq!(rows.len(), 2);
        let addon = &rows[1];
        assert!(addon.free_package && !rows[0].free_package);
        assert!(addon.url(11, "us", 10).unwrap().contains("/sub/101/"));
        assert!(crate::cart::edition_item(addon).is_none());
        for (k, v) in [
            ("is_free_license", json!(false)),
            ("is_free_to_keep", json!(true)),
            ("final_price_in_cents", json!(100)),
            ("discount_pct", json!(100)),
            ("packageid", json!(100)),
            ("requires_shipping", json!(true)),
            ("recurrence_info", json!({})),
        ] {
            let mut invalid = pass.clone();
            invalid[k] = v;
            assert_eq!(collect_for(&base, &invalid).len(), 1, "{k}");
        }
        assert!(collect_for(&Value::Null, &pass).is_empty());
        assert!(collect_for(&pass, &pass).is_empty());
    }
}
