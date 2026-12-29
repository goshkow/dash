//! Prices stay tied to a single regional Steam purchase option. Never combine
//! a bundle's total discount with its partially discounted component prices.
use super::{now, package_price, steam_amount, text, Value};
use crate::free_license::Offer;

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn hidden(option: &Value) -> bool {
    option["hide_discount_pct_for_compliance"] == true
        || option["price_cannot_be_displayed_as_discount"] == true
}

fn bundle_discount(option: &Value) -> bool {
    !option["combined_discount_pct"].is_null()
        || option["discount_pct"].is_null() && !option["bundle_discount_pct"].is_null()
}

// Steam frequently omits currency_code. When one display string is missing,
// use the other only as proof of the currency, never as the missing amount.
pub(super) fn currency<'a>(cc: &str, option: &'a Value) -> &'a str {
    let code = text(&option["currency_code"]);
    if !code.is_empty() {
        return code;
    }
    for field in ["formatted_final_price", "formatted_original_price"] {
        let label = text(&option[field]);
        if cc.eq_ignore_ascii_case("ua")
            && (label.contains('₴') || label.contains("UAH") || label.contains("грн"))
        {
            return "UAH";
        }
        if cc.eq_ignore_ascii_case("us")
            && (label.starts_with('$') || label.starts_with("US$") || label.contains("USD"))
        {
            return "USD";
        }
    }
    ""
}

pub(super) fn paid(cc: &str, option: &Value) -> Option<(String, u32)> {
    let pct = [
        "combined_discount_pct",
        "discount_pct",
        "bundle_discount_pct",
    ]
    .into_iter()
    .map(|key| &option[key])
    .find(|v| !v.is_null());
    let sale = match pct {
        Some(v) => number(v)?,
        None => 0,
    };
    if sale >= 100
        || number(&option["final_price_in_cents"])? == 0
        || option["is_free_to_keep"] == true
        || option["is_free_license"] == true
    {
        return None;
    }
    if sale > 0 {
        let at = now();
        for rule in option["active_discounts"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(option))
        {
            if let Some(end) = rule.get("discount_end_date") {
                if number(end)? <= at {
                    return None;
                }
            }
        }
    }
    let cost = package_price(cc, option).filter(|s| crate::product::paid_label(s))?;
    Some((cost, if hidden(option) { 0 } else { sale as u32 }))
}

pub(super) fn original(cc: &str, row: &Value, sale: u32, terms: Option<&Offer>) -> Option<String> {
    let best = &row["best_purchase_option"];
    let option = match sale {
        1..=99 => best,
        100 => {
            let &Offer::Giveaway { package, ends } = terms? else {
                return None;
            };
            std::iter::once(best)
                .chain(row["purchase_options"].as_array().into_iter().flatten())
                .find(|v| {
                    v["is_free_to_keep"] == true
                        && number(&v["packageid"]) == Some(package.into())
                        && number(&v["free_to_keep_ends"]) == Some(ends)
                        && number(&v["final_price_in_cents"]) == Some(0)
                })?
        }
        _ => return None,
    };
    let (old, label) = if bundle_discount(option) {
        (
            "price_before_bundle_discount",
            "formatted_price_before_bundle_discount",
        )
    } else {
        ("original_price_in_cents", "formatted_original_price")
    };
    if hidden(option) || number(&option[old])? <= number(&option["final_price_in_cents"])? {
        return None;
    }
    steam_amount(cc, &option[old], currency(cc, option), text(&option[label]))
        .filter(|s| crate::product::paid_label(s))
}

pub(super) fn featured(cc: &str, item: &Value) -> Option<(String, u32, Option<String>)> {
    let currency = text(&item["currency"]);
    let cost = steam_amount(cc, &item["final_price"], currency, "")?;
    let sale = number(&item["discount_percent"])
        .filter(|n| *n < 100 && !hidden(item))
        .unwrap_or_default() as u32;
    let original = if sale > 0 && number(&item["original_price"]) > number(&item["final_price"]) {
        steam_amount(cc, &item["original_price"], currency, "")
    } else {
        None
    };
    Some((cost, sale, original))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preview_requires_actual_regional_amounts_for_both_prices() {
        let mut item = json!({"currency":"UAH","original_price":89900,
            "final_price":58400,"discount_percent":35});
        assert_eq!(
            featured("ua", &item),
            Some(("584 ₴".into(), 35, Some("899 ₴".into())))
        );
        assert!(featured("us", &item).is_none());
        item["original_price"] = Value::Null;
        assert_eq!(featured("ua", &item).unwrap().2, None);
        item["final_price"] = json!(0);
        assert!(featured("ua", &item).is_none());
    }

    #[test]
    fn bundle_uses_the_combined_percentage_and_its_own_original_amount() {
        let mut row = json!({"best_purchase_option":{
            "formatted_final_price":"770,00₴","final_price_in_cents":"77000",
            "original_price_in_cents":"193000","price_before_bundle_discount":"209800",
            "discount_pct":60,"combined_discount_pct":63}});
        let quote = |v: &Value| paid("ua", &v["best_purchase_option"]);
        assert_eq!(quote(&row), Some(("770 ₴".into(), 63)));
        assert_eq!(original("ua", &row, 63, None).as_deref(), Some("2098 ₴"));
        row["best_purchase_option"]["hide_discount_pct_for_compliance"] = json!(true);
        assert_eq!(quote(&row), Some(("770 ₴".into(), 0)));
        assert_eq!(original("ua", &row, 63, None), None);
        row["best_purchase_option"]["active_discounts"] = json!([{"discount_end_date":1}]);
        assert_eq!(quote(&row), None);
    }

    #[test]
    fn a_giveaway_cannot_take_a_price_from_the_paid_edition() {
        let ends = now() + 300;
        let mut row = json!({
            "best_purchase_option":{"packageid":3,"original_price_in_cents":45000,
                "final_price_in_cents":30000,"currency_code":"UAH"},
            "purchase_options":[{"packageid":4,"is_free_to_keep":true,"free_to_keep_ends":ends,
                "currency_code":"UAH","original_price_in_cents":25000,"final_price_in_cents":0}]
        });
        let terms = Offer::Giveaway { package: 4, ends };
        assert_eq!(
            original("ua", &row, 100, Some(&terms)).as_deref(),
            Some("250 ₴")
        );
        row["purchase_options"][0]["packageid"] = json!(5);
        assert!(original("ua", &row, 100, Some(&terms)).is_none());
    }
}
