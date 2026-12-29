//! Steam Community's Games tab requires a signed-in viewer. Use the existing
//! DASH CM session so Steam applies the target's game-details privacy rules.
use dash_cm::discovery::{Discovery, Failure};
pub(crate) use dash_cm::profile_games::Item;

pub(super) const HIDDEN: &str = "Steam не открыл список игр этого профиля";

fn visible(result: Result<Vec<Item>, Failure>) -> Result<Vec<Item>, &'static str> {
    match result {
        Ok(items) if !items.is_empty() => Ok(items),
        Ok(_) | Err(Failure::Rejected(15)) => Err(HIDDEN),
        Err(Failure::Disconnected) => Err("Соединение со Steam прервано"),
        Err(Failure::Rejected(84)) => Err("Слишком много запросов. Попробуйте позже"),
        Err(_) => Err("Не удалось загрузить список игр Steam"),
    }
}

pub(crate) async fn load(api: Discovery, owner: u64) -> Result<Vec<Item>, &'static str> {
    visible(api.profile_games(owner).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_response_does_not_claim_user_owns_zero_games() {
        assert_eq!(visible(Ok(vec![])).unwrap_err(), HIDDEN);
        assert_eq!(visible(Err(Failure::Rejected(15))).unwrap_err(), HIDDEN);
        for error in [
            Failure::Disconnected,
            Failure::Rejected(84),
            Failure::Unconfirmed,
        ] {
            assert_ne!(visible(Err(error)).unwrap_err(), HIDDEN);
        }
        let game = Item {
            app: 440,
            title: "TF2".into(),
            ..Default::default()
        };
        assert_eq!(visible(Ok(vec![game])).unwrap()[0].app, 440);
    }
}
