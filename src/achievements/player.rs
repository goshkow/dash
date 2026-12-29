//! Browsing achievements is independent of the preferred launch account.
use super::Owner;
use crate::{model::Target, Cx, Launcher, P};

impl Launcher {
    pub(super) fn award_owner(&self, id: u32) -> Option<Owner> {
        let active = Owner::current(&self.rt)?;
        let target = Target::Steam(id);
        let owners = self.rt.owners(&target);
        let generation = self
            .rt
            .achievements
            .picked
            .get(&id)
            .copied()
            .filter(|slot| owners.contains(slot))
            .or_else(|| self.rt.preferred_owner(&target))
            .or_else(|| {
                owners
                    .contains(&active.generation)
                    .then_some(active.generation)
            })
            .or_else(|| owners.first().copied())?;
        let account = self.rt.all_steam().find(|s| s.generation == generation)?;
        Some(Owner {
            steam: account.id?,
            generation,
            profile: active.profile,
        })
    }

    pub(crate) fn award_identity(&self, id: u32) -> Option<(u64, u64)> {
        self.award_owner(id).map(|who| (who.generation, who.steam))
    }

    pub(crate) fn award_player(&self, id: u32) -> Option<(u64, String, bool)> {
        let user = self.award_owner(id)?;
        let multiple = self.rt.owners(&Target::Steam(id)).len() > 1;
        if !multiple && user.generation == self.rt.steam.generation {
            return None;
        }
        let account = self
            .rt
            .all_steam()
            .find(|s| s.generation == user.generation)?;
        let name = if account.name.trim().is_empty() {
            format!("Steam · {:04}", user.steam % 10000)
        } else {
            account.name.clone()
        };
        Some((user.generation, name, multiple))
    }

    pub(crate) fn next_award_player(&mut self, id: u32, current: u64, cx: &mut Cx) {
        let P::Awards(i) = self.page else { return };
        if self.games.get(i).is_some_and(|g| g.steam == id)
            && self.cycle_game_player(i, current, cx)
        {
            self.studio.award_filter = 0;
            self.scroll = 0.;
            self.target = 0.;
            cx.notify();
        }
    }
}
