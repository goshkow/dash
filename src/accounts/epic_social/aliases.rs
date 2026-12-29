//! Epic's signed-in friends summary includes the caller's private nicknames.
//! https://github.com/LeleDerGrasshalmi/FortniteEndpointsDocumentation/tree/main/EpicGames/FriendsService/Friends
use super::*;

pub(crate) const ALIAS_MAX: usize = 16;
const STALE: &str = "Дружба или псевдоним изменились. Откройте карточку заново.";
const INVALID_ALIAS: &str = "Введите псевдоним длиной от 3 до 16 символов.";
type Aliases = HashMap<u64, String>;

#[derive(Deserialize)]
struct Summary {
    friends: Vec<Friend>,
    incoming: Vec<Friend>,
    outgoing: Vec<Friend>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Friend {
    account_id: String,
    alias: Option<String>,
}

pub(crate) fn valid_alias(value: &str) -> bool {
    value.trim() == value
        && (3..=ALIAS_MAX).contains(&value.chars().count())
        && safe_display_name(value)
        && value.chars().all(|c| {
            !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '\'')
        })
}

impl Summary {
    fn decode(self, owner: &str) -> Result<(Relations, Aliases)> {
        let mut states = Relations::new();
        let mut aliases = Aliases::new();
        for (relation, entries) in [
            (Relation::Friend, self.friends),
            (Relation::Incoming, self.incoming),
            (Relation::Outgoing, self.outgoing),
        ] {
            for entry in entries {
                let id = entry.account_id.to_ascii_lowercase();
                if !epic_id(&id) || id == owner || states.insert(id.clone(), relation).is_some() {
                    return Err(INVALID);
                }
                if relation == Relation::Friend {
                    if let Some(alias) = entry.alias.filter(|s| s.is_empty() || valid_alias(s)) {
                        aliases.insert(contact_id(&id), alias);
                    }
                }
            }
        }
        Ok((states, aliases))
    }
}

impl Session {
    pub(super) async fn summary(&self) -> Result<(Relations, Aliases)> {
        let url = format!("{FRIENDS}/v1/{}/summary", self.owner);
        match self.read::<Summary>(self.client.get(url)).await {
            Ok(summary) => summary.decode(&self.owner),
            // Preserve the old list for clients with basic relationship access
            // only. Never carry private aliases over from an older poll.
            Err(FORBIDDEN | NOT_FOUND | INVALID) => Ok((self.states().await?, Aliases::new())),
            Err(error) => Err(error),
        }
    }

    fn alias_request(
        &self,
        peer: &Peer,
        before: &str,
        after: &str,
        current: &Friend,
    ) -> Result<RequestBuilder> {
        verify_target(&self.owner, peer)?;
        if !current.account_id.eq_ignore_ascii_case(&peer.account)
            || current.alias.as_deref() != Some(before)
            || before == after
        {
            return Err(STALE);
        }
        if !after.is_empty() && !valid_alias(after) {
            return Err(INVALID_ALIAS);
        }
        let url = format!("{FRIENDS}/v1/{}/friends/{}/alias", self.owner, peer.account);
        let request = if after.is_empty() {
            self.client.delete(url)
        } else {
            self.client.put(url).body(after.to_owned())
        };
        Ok(request.header(reqwest::header::CONTENT_TYPE, "text/plain"))
    }
}

impl Roster {
    /// Some("") means nickname support is available, but none is set.
    pub(crate) fn alias(&self, owner: &str, id: u64) -> Option<&str> {
        let value = self.aliases.get(&id)?;
        self.profile(owner, id)?;
        Some(value)
    }

    pub(crate) fn confirm_alias(&mut self, peer: &Peer, before: &str, after: String) {
        if self.alias(&peer.owner, peer.id) == Some(before) && self.friend(peer.id) == Some(peer) {
            self.aliases.insert(peer.id, after);
        }
    }
}

pub(crate) async fn save_alias(
    api: &EpicGames,
    peer: &Peer,
    before: &str,
    after: &str,
    change: super::super::epic::FriendChange,
) -> Result<()> {
    let session = Session::new(api)?;
    verify_target(&session.owner, peer)?;
    if !change.current() {
        return Err(STALE);
    }
    let url = format!("{FRIENDS}/v1/{}/friends/{}", session.owner, peer.account);
    let current: Friend = session.read(session.client.get(url)).await.map_err(|e| {
        if e == NOT_FOUND {
            STALE
        } else {
            e
        }
    })?;
    let request = session.alias_request(peer, before, after, &current)?;
    if !change.current() {
        return Err(STALE);
    }
    let response = request
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|_| "Нет подтверждения от Epic Games. Проверьте псевдоним.")?;
    match response.status() {
        StatusCode::NO_CONTENT => Ok(()),
        StatusCode::BAD_REQUEST => Err("Epic Games не принимает этот псевдоним."),
        StatusCode::NOT_FOUND | StatusCode::CONFLICT => Err(STALE),
        code if code.is_success() => Err("Проверьте псевдоним после обновления списка."),
        code => check_status(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_confirmed_friends_have_owner_private_nicknames() {
        let (owner, mut roster) = Roster::preview();
        let peer = roster.contacts[0].id;
        let stranger = "c".repeat(32);
        let mut data = json!({
            "friends": [{"accountId":roster.friend(peer).unwrap().account, "alias":"Искра"}],
            "incoming": [{"accountId":stranger,"alias":"Private"}],
            "outgoing": [{"accountId":"d".repeat(32)}]
        });
        let (states, aliases) = serde_json::from_value::<Summary>(data.clone())
            .unwrap()
            .decode(&owner)
            .unwrap();
        assert_eq!(states.len(), 3);
        assert_eq!(states[&stranger], Relation::Incoming);
        assert_eq!(states[&"d".repeat(32)], Relation::Outgoing);
        assert_eq!(aliases.len(), 1);
        roster.aliases = aliases;
        assert_eq!(roster.alias(&owner, peer), Some("Искра"));
        assert_eq!(roster.alias(&stranger, peer), None);
        assert_eq!(roster.contacts[0].name, "Mira");
        let target = roster.friend(peer).unwrap().clone();
        roster.confirm_alias(&target, "stale", "Wrong".into());
        assert_eq!(roster.alias(&owner, peer), Some("Искра"));
        roster.confirm_alias(&target, "Искра", String::new());
        assert_eq!(roster.alias(&owner, peer), Some(""));
        roster.forget(peer);
        assert!(roster.aliases.is_empty());
        data["incoming"][0]["accountId"] = json!(target.account);
        assert!(serde_json::from_value::<Summary>(data)
            .unwrap()
            .decode(&owner)
            .is_err());
    }

    #[test]
    fn nickname_writes_are_bound_to_the_exact_friend_and_current_value() {
        let (owner, roster) = Roster::preview();
        let peer = roster.friend(roster.contacts[0].id).unwrap();
        let mut session = Session {
            client: Client::new(),
            owner,
            token: String::new(),
        };
        let mut current = Friend {
            account_id: peer.account.clone(),
            alias: Some("Мира".into()),
        };
        let edit = session
            .alias_request(peer, "Мира", "Север", &current)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(edit.method(), Method::PUT);
        assert_eq!(edit.headers()["content-type"], "text/plain");
        assert_eq!(edit.body().unwrap().as_bytes().unwrap(), "Север".as_bytes());
        let remove = session
            .alias_request(peer, "Мира", "", &current)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(remove.method(), Method::DELETE);
        assert_eq!(remove.url(), edit.url());
        assert_eq!(
            remove.url().as_str(),
            format!(
                "{FRIENDS}/v1/{}/friends/{}/alias",
                session.owner, peer.account
            )
        );
        assert!(remove.body().is_none());
        for bad in [
            "Аб",
            "Тест\n",
            "Кто\u{202e}то",
            "12345678901234567",
            "name#",
            "Мира",
        ] {
            assert!(session.alias_request(peer, "Мира", bad, &current).is_err());
        }
        assert!(session.alias_request(peer, "Друг", "", &current).is_err());
        current.account_id = "f".repeat(32);
        assert!(session
            .alias_request(peer, "Мира", "Новое", &current)
            .is_err());
        current.account_id = peer.account.clone();
        session.owner = "e".repeat(32);
        assert!(session
            .alias_request(peer, "Мира", "Новое", &current)
            .is_err());
    }
}
