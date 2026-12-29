//! Storefront operations, checked against Epic's ClientIndex (2026-12-21).
//! The removal receipt contains only a boolean; confirm membership by ID.
use super::{client, country_code, post, read, valid_id, wishlist, Snapshot, MAX_ITEMS};
use egs_api::EpicGames;
use serde_json::{json, Value};
use std::{future::Future, time::Duration};

const ADD: &str = r#"
mutation DashWishlistAdd($namespace: String!, $offerId: String!) {
  Wishlist {
    addToWishlist(namespace: $namespace, offerId: $offerId) {
      success
      wishlistItem { namespace offerId }
    }
  }
}"#;

const REMOVE: &str = r#"
mutation DashWishlistRemove($namespace: String!, $offerId: String!, $operation: RemoveOperation!) {
  Wishlist {
    removeFromWishlist(namespace: $namespace, offerId: $offerId, operation: $operation) {
      success
    }
  }
}"#;

pub(in crate::wishlist) async fn change(
    api: &EpicGames,
    user: &str,
    country: &str,
    namespace: &str,
    offer_id: &str,
    add: bool,
) -> Result<Snapshot, ()> {
    let client = client()?;
    let send = |body| post(&client, api, user, body);
    tokio::time::timeout(
        Duration::from_secs(45),
        apply(send, country, namespace, offer_id, add),
    )
    .await
    .map_err(|_| ())?
}

async fn apply<F: Future<Output = Result<Value, ()>>>(
    mut send: impl FnMut(Value) -> F,
    country: &str,
    namespace: &str,
    offer_id: &str,
    add: bool,
) -> Result<Snapshot, ()> {
    let country = country_code(country)?;
    if !valid_id(namespace) || !valid_id(offer_id) {
        return Err(());
    }
    let key = (namespace.to_owned(), offer_id.to_owned());
    // Reconcile edits in another launcher since the user opened the page.
    // Never toggle blindly or repeat a mutation on an ambiguous response.
    let before = read(&mut send, None).await?;
    if before.ids.contains(&key) != add {
        if add && before.ids.len() >= MAX_ITEMS {
            return Err(());
        }
        let body = if add {
            json!({
                "operationName":"DashWishlistAdd", "query":ADD,
                "variables":{"namespace":namespace, "offerId":offer_id}
            })
        } else {
            json!({
                "operationName":"DashWishlistRemove", "query":REMOVE,
                "variables":{"namespace":namespace, "offerId":offer_id, "operation":"REMOVE"}
            })
        };
        let reply = send(body).await?;
        let receipt = &wishlist(&reply)?[if add {
            "addToWishlist"
        } else {
            "removeFromWishlist"
        }];
        if receipt["success"] != true
            || (add
                && (receipt["wishlistItem"]["namespace"] != namespace
                    || receipt["wishlistItem"]["offerId"] != offer_id))
        {
            return Err(());
        }
    }
    let after = read(&mut send, Some(&country)).await?;
    (after.ids.contains(&key) == add).then_some(after).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, future::ready};

    fn page(rows: Value) -> Value {
        json!({"data":{"Wishlist":{"wishlistItems":{"elements":rows}}}})
    }

    fn present() -> Value {
        page(json!([{"namespace":"series", "offerId":"edition", "offer":null}]))
    }

    fn added() -> Value {
        json!({"data":{"Wishlist":{"addToWishlist":{
            "success":true, "wishlistItem":{"namespace":"series","offerId":"edition"}
        }}}})
    }

    fn removed() -> Value {
        json!({"data":{"Wishlist":{"removeFromWishlist":{"success":true}}}})
    }

    // Never build a client or touch network/account state in protocol tests.
    fn simulate(add: bool, replies: Vec<Value>) -> (Result<Snapshot, ()>, Vec<Value>) {
        let mut replies = VecDeque::from(replies);
        let mut sent = Vec::new();
        let send = |request| {
            sent.push(request);
            ready(replies.pop_front().ok_or(()))
        };
        let result = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(apply(send, "ua", "series", "edition", add));
        (result, sent)
    }

    #[test]
    fn addition_checks_both_ids_and_preserves_invisible_membership() {
        let other = page(json!([{"namespace":"other", "offerId":"edition"}]));
        let (result, sent) = simulate(
            true,
            vec![other, page(json!([])), added(), present(), page(json!([]))],
        );
        let snapshot = result.unwrap();
        assert!(snapshot.items.is_empty());
        assert!(snapshot.ids.contains(&("series".into(), "edition".into())));
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[1]["variables"]["start"], 1);
        assert_eq!(sent[2]["query"], ADD);
        assert_eq!(
            sent[2]["variables"],
            json!({"namespace":"series","offerId":"edition"})
        );
        assert_eq!(sent[3]["variables"]["country"], "UA");
        assert_eq!(sent[4]["variables"]["start"], 1);
    }

    #[test]
    fn removal_needs_a_complete_reread_and_cannot_record_a_purchase() {
        let initial = vec![present(), page(json!([])), removed()];
        let (result, sent) = simulate(false, [initial.clone(), vec![page(json!([]))]].concat());
        assert!(result.unwrap().ids.is_empty());
        assert_eq!(sent[2]["query"], REMOVE);
        assert_eq!(
            sent[2]["variables"],
            json!({
                "namespace":"series","offerId":"edition","operation":"REMOVE"
            })
        );
        for tail in [
            vec![],
            vec![present(), page(json!([]))],
            vec![page(Value::Null)],
        ] {
            let (result, sent) = simulate(false, [initial.clone(), tail].concat());
            assert!(result.is_err());
            assert_eq!(sent.iter().filter(|r| r["query"] == REMOVE).count(), 1);
        }
    }

    #[test]
    fn another_client_already_applied_the_edit_or_preflight_is_incomplete() {
        let (result, sent) = simulate(
            true,
            vec![present(), page(json!([])), present(), page(json!([]))],
        );
        assert!(result.is_ok());
        assert!(sent
            .iter()
            .all(|r| r["query"] != ADD && r["query"] != REMOVE));
        for replies in [
            vec![present()],
            vec![present(), present()],
            vec![page(json!([{"namespace":"series", "offerId":""}]))],
            vec![
                json!({"errors":[{"message":"forbidden"}],"data":{"Wishlist":{"wishlistItems":{"elements":[]}}}}),
            ],
        ] {
            let (result, sent) = simulate(true, replies);
            assert!(result.is_err());
            assert!(sent
                .iter()
                .all(|r| r["query"] != ADD && r["query"] != REMOVE));
        }
    }

    #[test]
    fn invalid_inputs_and_full_wishlists_never_authorize_an_addition() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for (country, namespace, offer) in [
            ("FR", "", "edition"),
            ("US", "series", "game/edition"),
            ("US", "series", "other:game"),
            ("wrong", "series", "edition"),
        ] {
            let send = |_| -> std::future::Ready<Result<Value, ()>> {
                panic!("unexpected request for invalid input")
            };
            assert!(rt
                .block_on(apply(send, country, namespace, offer, true))
                .is_err());
        }

        let mut pages: Vec<_> = (0..MAX_ITEMS)
            .step_by(super::super::PAGE)
            .map(|start| {
                let rows = (start..start + super::super::PAGE)
                    .map(|i| json!({"namespace":"series", "offerId":i.to_string()}))
                    .collect();
                page(Value::Array(rows))
            })
            .collect();
        pages.push(page(json!([])));
        let (result, sent) = simulate(true, pages);
        assert!(result.is_err());
        assert!(sent
            .iter()
            .all(|body| body["operationName"] == "DashWishlistIds"));
        assert_eq!(sent.last().unwrap()["variables"]["start"], MAX_ITEMS);
    }

    #[test]
    fn rejected_malformed_and_ambiguous_additions_are_never_retried() {
        let mut wrong_id = added();
        wrong_id["data"]["Wishlist"]["addToWishlist"]["wishlistItem"]["offerId"] = json!("base");
        let mut wrong_namespace = added();
        wrong_namespace["data"]["Wishlist"]["addToWishlist"]["wishlistItem"]["namespace"] =
            json!("other");
        let mut rejected = added();
        rejected["data"]["Wishlist"]["addToWishlist"]["success"] = json!(false);
        let mut partial = added();
        partial["errors"] = json!([{"message":"denied"}]);
        for reply in [
            wrong_id,
            wrong_namespace,
            rejected,
            partial,
            removed(),
            Value::Null,
        ] {
            let (result, sent) = simulate(true, vec![page(json!([])), reply]);
            assert!(result.is_err());
            assert_eq!(sent.len(), 2);
        }
        assert!(
            simulate(true, vec![page(json!([])), added(), page(json!([]))])
                .0
                .is_err()
        );
        assert!(simulate(true, vec![page(json!([]))]).0.is_err());
    }
}
