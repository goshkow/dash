//! Personal Steam cart on the authenticated CM connection.
//! https://github.com/SteamDatabase/Protobufs/blob/master/webui/service_accountcart.proto
use crate::{
    Duration, timeout,
    wishlist::{Failure, Wishlist},
};
use prost::Message;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub enum Item {
    Package(u32),
    Bundle(u32),
}

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub enum Action {
    Read,
    Add(Item),
    Remove(u64, Item),
}

#[derive(Clone, Debug)]
pub struct Cart {
    pub lines: Vec<Line>,
    pub subtotal: Option<String>,
    pub valid: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Line {
    pub id: u64,
    pub item: Item,
    /// Steam's formatted price when the item was added.
    pub price: Option<String>,
    pub valid: bool,
    pub gift: bool,
    pub private: bool,
}

impl Item {
    fn valid(self) -> bool {
        let (Self::Package(id) | Self::Bundle(id)) = self;
        !matches!(id, 0 | u32::MAX)
    }
}

fn valid_line(id: u64) -> bool {
    !matches!(id, 0 | u64::MAX)
}

// GetCart and AddItemsToCart share the country field. Only an explicit Add
// sends field 2, with a single package or bundle and no gift or billing data.
#[derive(Message)]
struct Request {
    #[prost(string, required, tag = "1")]
    country: String,
    #[prost(message, repeated, tag = "2")]
    items: Vec<Offer>,
}

#[derive(Message)]
struct Offer {
    #[prost(uint32, tag = "1")]
    package: u32,
    #[prost(uint32, tag = "2")]
    bundle: u32,
}

#[derive(Message)]
struct Remove {
    #[prost(uint64, required, tag = "1")]
    id: u64,
    #[prost(string, required, tag = "2")]
    country: String,
}

impl Request {
    fn read(country: &str, action: Action, expected: Option<&Line>) -> Result<Self, Failure> {
        let valid = match (action, expected) {
            (Action::Read, None) => true,
            (Action::Add(item), None) => item.valid(),
            (Action::Remove(id, item), Some(line)) => {
                valid_line(id) && item.valid() && line.id == id && line.item == item
            }
            _ => false,
        };
        if !valid || country.len() != 2 || !country.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(Failure::Unconfirmed);
        }
        let country = country.to_ascii_uppercase();
        if matches!(country.as_str(), "XX" | "ZZ") {
            return Err(Failure::Unconfirmed);
        }
        Ok(Self {
            country,
            items: vec![],
        })
    }

    fn add(&self, item: Item) -> Self {
        let (package, bundle) = match item {
            Item::Package(id) => (id, 0),
            Item::Bundle(id) => (0, id),
        };
        Self {
            country: self.country.clone(),
            items: vec![Offer { package, bundle }],
        }
    }
}

#[derive(Message)]
struct Empty {}

#[derive(Message)]
struct Reply {
    #[prost(message, optional, tag = "1")]
    cart: Option<Contents>,
}

#[derive(Message)]
struct Contents {
    #[prost(message, repeated, tag = "1")]
    lines: Vec<Row>,
    #[prost(message, optional, tag = "2")]
    subtotal: Option<Amount>,
    #[prost(bool, tag = "3")]
    valid: bool,
}

#[derive(Message)]
struct Row {
    #[prost(uint64, tag = "1")]
    id: u64,
    // Decode the varints wide to reject IDs that would truncate to another offer.
    #[prost(uint64, tag = "3")]
    package: u64,
    #[prost(uint64, tag = "4")]
    bundle: u64,
    #[prost(bool, tag = "8")]
    valid: bool,
    #[prost(message, optional, tag = "11")]
    price_when_added: Option<Amount>,
    #[prost(message, optional, tag = "12")]
    gift_info: Option<Empty>,
    #[prost(message, optional, tag = "13")]
    flags: Option<Flags>,
}

#[derive(Message)]
struct Flags {
    #[prost(bool, tag = "1")]
    gift: bool,
    #[prost(bool, tag = "2")]
    private: bool,
}

#[derive(Message)]
struct Amount {
    #[prost(string, tag = "3")]
    formatted: String,
}

fn price(amount: Option<Amount>) -> Option<String> {
    let value = amount?.formatted;
    (!value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control))
        .then_some(value)
}

impl Reply {
    fn parse(self) -> Result<Cart, Failure> {
        let cart = self.cart.ok_or(Failure::Unconfirmed)?;
        let mut ids = HashSet::new();
        let mut lines = Vec::with_capacity(cart.lines.len());
        for row in cart.lines {
            let item = match (row.package, row.bundle) {
                (id, 0) => Item::Package(u32::try_from(id).map_err(|_| Failure::Unconfirmed)?),
                (0, id) => Item::Bundle(u32::try_from(id).map_err(|_| Failure::Unconfirmed)?),
                _ => return Err(Failure::Unconfirmed),
            };
            if !item.valid() || !valid_line(row.id) || !ids.insert(row.id) {
                return Err(Failure::Unconfirmed);
            }
            let flags = row.flags.unwrap_or_default();
            lines.push(Line {
                id: row.id,
                item,
                price: price(row.price_when_added),
                valid: row.valid,
                gift: flags.gift || row.gift_info.is_some(),
                private: flags.private,
            });
        }
        Ok(Cart {
            lines,
            subtotal: price(cart.subtotal),
            valid: cart.valid,
        })
    }
}

impl Cart {
    fn contains_personal(&self, item: Item) -> bool {
        self.lines.iter().any(|l| !l.gift && l.item == item)
    }

    fn remove(&self, expected: &Line, country: &str) -> Result<Remove, Failure> {
        // A gift, private purchase, validity flag or formatted price can change
        // in another client while the same line ID and offer remain in the cart.
        if !self.lines.contains(expected) {
            return Err(Failure::Unconfirmed);
        }
        Ok(Remove {
            id: expected.id,
            country: country.to_owned(),
        })
    }

    fn confirmed(self, action: Action) -> Result<Self, Failure> {
        let done = match action {
            Action::Read => true,
            Action::Add(item) => self.contains_personal(item),
            Action::Remove(id, _) => self.lines.iter().all(|l| l.id != id),
        };
        done.then_some(self).ok_or(Failure::Unconfirmed)
    }
}

impl Wishlist {
    async fn read_cart(&self, owner: u64, query: &Request) -> Result<Cart, Failure> {
        self.call::<Reply>(owner, "AccountCart.GetCart#1", query)
            .await?
            .parse()
    }

    /// Check the current lines before editing. Send at most one mutation, and
    /// confirm it with GetCart even if the mutation returned an embedded cart.
    /// Removals require the exact line displayed at confirmation. The snapshot
    /// is compared locally and never serialized into the Steam request.
    pub async fn cart(
        &self,
        owner: u64,
        country: &str,
        action: Action,
        expected: Option<&Line>,
    ) -> Result<Cart, Failure> {
        let query = Request::read(country, action, expected)?;
        timeout(Duration::from_secs(18), async {
            let current = self.read_cart(owner, &query).await?;
            match action {
                Action::Read => return Ok(current),
                Action::Add(item) if current.contains_personal(item) => return Ok(current),
                Action::Add(item) => {
                    self.call::<Empty>(owner, "AccountCart.AddItemsToCart#1", &query.add(item))
                        .await?;
                }
                Action::Remove(..) => {
                    let remove =
                        current.remove(expected.ok_or(Failure::Unconfirmed)?, &query.country)?;
                    self.call::<Empty>(owner, "AccountCart.RemoveItemFromCart#1", &remove)
                        .await?;
                }
            }
            self.read_cart(owner, &query).await?.confirmed(action)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Item::{Bundle, Package};

    fn decode(bytes: &[u8]) -> Result<Cart, Failure> {
        Reply::decode(bytes)
            .map_err(|_| Failure::Unconfirmed)?
            .parse()
    }

    fn sample() -> Cart {
        // A private package and a gift bundle with the same numeric offer ID.
        decode(&[
            10, 37, 10, 17, 8, 172, 2, 24, 42, 64, 1, 90, 4, 26, 2, b'$', b'5', 106, 2, 16, 1, 10,
            8, 8, 22, 32, 42, 106, 2, 8, 1, 18, 4, 26, 2, b'$', b'8', 24, 1,
        ])
        .unwrap()
    }

    #[test]
    fn exact_country_and_offer_wire_fields() {
        let query = Request::read("pL", Action::Read, None).unwrap();
        assert_eq!(query.encode_to_vec(), [10, 2, b'P', b'L']);
        assert_eq!(
            query.add(Package(440)).encode_to_vec(),
            [10, 2, b'P', b'L', 18, 3, 8, 184, 3]
        );
        assert_eq!(
            query.add(Bundle(440)).encode_to_vec(),
            [10, 2, b'P', b'L', 18, 3, 16, 184, 3]
        );
        let cart = sample();
        let remove = cart.remove(&cart.lines[0], &query.country).unwrap();
        assert_eq!(remove.encode_to_vec(), [8, 172, 2, 18, 2, b'P', b'L']);
    }

    #[test]
    fn reject_invalid_inputs_before_lookup() {
        for cc in ["", "R", "RU ", "xx", "Zz", "r1", "Я"] {
            assert_eq!(
                Request::read(cc, Action::Read, None).unwrap_err(),
                Failure::Unconfirmed
            );
        }
        for action in [
            Action::Add(Package(0)),
            Action::Add(Bundle(u32::MAX)),
            Action::Remove(1, Package(u32::MAX)),
            Action::Remove(0, Package(42)),
            Action::Remove(u64::MAX, Bundle(42)),
        ] {
            let expected = match action {
                Action::Remove(id, item) => Some(Line {
                    id,
                    item,
                    ..sample().lines[0].clone()
                }),
                _ => None,
            };
            assert_eq!(
                Request::read("US", action, expected.as_ref()).unwrap_err(),
                Failure::Unconfirmed
            );
        }
    }

    #[test]
    fn server_prices_flags_and_personal_membership() {
        let cart = sample();
        assert!(cart.valid);
        assert_eq!(cart.subtotal.as_deref(), Some("$8"));
        let [first, second] = &cart.lines[..] else {
            panic!()
        };
        assert!(first.valid && first.private && !first.gift);
        assert_eq!(first.price.as_deref(), Some("$5"));
        assert!(!second.valid && !second.private && second.gift);
        assert_eq!(second.price, None);
        assert!(cart.contains_personal(Package(42)));
        assert!(!cart.contains_personal(Bundle(42)));
        assert!(cart.confirmed(Action::Add(Package(42))).is_ok());
        assert_eq!(
            sample().confirmed(Action::Add(Bundle(42))).unwrap_err(),
            Failure::Unconfirmed
        );
        // A gift payload without flags is also distinct. Raw cents alone are
        // insufficient to display a localized subtotal.
        let gift = decode(&[10, 12, 10, 6, 8, 1, 32, 42, 98, 0, 18, 2, 8, 50]).unwrap();
        assert!(gift.lines[0].gift);
        assert_eq!(gift.subtotal, None);
    }

    #[test]
    fn removal_requires_a_current_matching_line_and_an_absent_id_afterwards() {
        let cart = sample();
        for (id, item) in [(7, Package(42)), (300, Bundle(42)), (22, Bundle(41))] {
            assert_eq!(
                cart.remove(
                    &Line {
                        id,
                        item,
                        ..cart.lines[0].clone()
                    },
                    "PL"
                )
                .unwrap_err(),
                Failure::Unconfirmed
            );
        }
        let remove = Action::Remove(22, Bundle(42));
        assert!(cart.remove(&cart.lines[1], "PL").is_ok());
        assert_eq!(cart.confirmed(remove).unwrap_err(), Failure::Unconfirmed);
        let remaining = decode(&[10, 6, 10, 4, 8, 1, 32, 42]).unwrap();
        assert!(remaining.confirmed(remove).is_ok());
        assert!(decode(&[10, 0]).unwrap().confirmed(remove).is_ok());
    }

    #[test]
    fn removal_needs_the_confirmed_offer_and_line_before_lookup() {
        let cart = sample();
        let line = &cart.lines[0];
        let action = Action::Remove(line.id, line.item);
        assert!(Request::read("PL", action, Some(line)).is_ok());
        assert!(Request::read("PL", action, None).is_err());
        for other in [
            Action::Remove(22, line.item),
            Action::Remove(line.id, Bundle(42)),
            Action::Add(line.item),
            Action::Read,
        ] {
            assert_eq!(
                Request::read("PL", other, Some(line)).unwrap_err(),
                Failure::Unconfirmed
            );
        }
    }

    #[test]
    fn changed_flags_or_price_require_another_confirmation() {
        let approved = sample();
        for (index, line) in approved.lines.iter().enumerate() {
            assert!(sample().remove(line, "PL").is_ok());
            for changed in [
                Line {
                    gift: !line.gift,
                    ..line.clone()
                },
                Line {
                    private: !line.private,
                    ..line.clone()
                },
                Line {
                    valid: !line.valid,
                    ..line.clone()
                },
                Line {
                    price: Some("$6".into()),
                    ..line.clone()
                },
            ] {
                let mut fresh = sample();
                fresh.lines[index] = changed;
                assert_eq!(fresh.remove(line, "PL").unwrap_err(), Failure::Unconfirmed);
            }
        }
        let mut missing = sample();
        missing.lines[0].price = None;
        assert_eq!(
            missing.remove(&approved.lines[0], "PL").unwrap_err(),
            Failure::Unconfirmed
        );
    }

    #[test]
    fn ambiguous_or_missing_reply_cannot_confirm_a_change() {
        for data in [
            &[][..],
            &[10, 2, 10],
            &[10, 4, 10, 2, 8, 1],
            &[10, 4, 10, 2, 24, 1],
            &[10, 8, 10, 6, 8, 1, 24, 42, 32, 42],
            &[10, 12, 10, 4, 8, 1, 24, 1, 10, 4, 8, 1, 32, 2],
            &[10, 10, 10, 8, 8, 1, 24, 129, 128, 128, 128, 16],
        ] {
            assert_eq!(decode(data).unwrap_err(), Failure::Unconfirmed);
        }
    }
}
