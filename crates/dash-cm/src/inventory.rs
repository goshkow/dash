//! Base games can have temporary access. DLC still needs a personal,
//! permanent grant. Neither can come from an inactive package.
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use steam_cm_protocol::protobuf::{CMsgClientLicenseList, c_msg_client_license_list::License};

// ClientLicenseList uses ELicenseFlags and ELicenseType, distinct from
// Steamworks EAppOwnershipFlags. See SteamRE/SteamKit, enums.steamd L220–253.
const RENEWAL_FAILED: u32 = 0x02;
const PENDING: u32 = 0x04;
const EXPIRED: u32 = 0x08;
const CANCELLED_BY_USER: u32 = 0x10;
const CANCELLED_BY_ADMIN: u32 = 0x20;
const FRAUD_LOCK: u32 = 0x400;
const NOT_ACTIVATED: u32 = 0x800;
const PENDING_REFUND: u32 = 0x2000;
const BORROWED: u32 = 0x4000;
const CANCELLED_BY_PARTNER: u32 = 0x40000;
const INACTIVE: u32 = RENEWAL_FAILED
    | PENDING
    | EXPIRED
    | CANCELLED_BY_ADMIN
    | FRAUD_LOCK
    | NOT_ACTIVATED
    | PENDING_REFUND
    | CANCELLED_BY_PARTNER;

fn unix_time() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn active_until(owner: u64, license: &License, now: u64) -> Option<u32> {
    let flags = license.flags.unwrap_or_default();
    let kind = license.license_type?;
    if flags & INACTIVE != 0 || !(1..=7).contains(&kind) {
        return None;
    }
    // A family loan can legitimately have a different lender. Other
    // identified owners cannot supply grants for this connection.
    if flags & BORROWED == 0
        && license
            .owner_id
            .is_some_and(|id| id != 0 && id != owner as u32)
    {
        return None;
    }
    // Type 5 explicitly permits usage beyond the included minutes.
    let limit = license.minute_limit.unwrap_or_default();
    if kind != 5 && limit > 0 && license.minutes_used.unwrap_or_default() >= limit {
        return None;
    }
    // A cancelled recurring subscription can retain its paid period. A
    // processing time bounds this proof, never a promise of renewal.
    let until = match license.time_next_process {
        None | Some(0 | u32::MAX) => u32::MAX,
        Some(t) if u64::from(t) > now => t,
        _ => return None,
    };
    if flags & CANCELLED_BY_USER != 0 && (!(3..=6).contains(&kind) || until == u32::MAX) {
        return None;
    }
    Some(until)
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Licenses {
    pub packages: Vec<u32>,
    pub direct: HashSet<u32>,
    deadlines: BTreeMap<u32, Vec<u32>>,
    owner: u64,
    // In-memory only, from this connection's ClientLicenseList. A PICS
    // lookup token is not proof of ownership and must never reach the UI.
    access: BTreeMap<u32, u64>,
}

impl std::fmt::Debug for Licenses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Licenses")
            .field("packages", &self.packages.len())
            .finish_non_exhaustive()
    }
}

impl Licenses {
    pub fn from_message(owner: u64, message: CMsgClientLicenseList) -> Option<Self> {
        Self::at(owner, message, unix_time().as_secs())
    }

    fn at(owner: u64, message: CMsgClientLicenseList, now: u64) -> Option<Self> {
        if !super::is_person(owner) || message.eresult != Some(1) {
            return None;
        }
        let mut result = Self {
            owner,
            ..Self::default()
        };
        let mut active = BTreeMap::<u32, u32>::new();
        let mut malformed = false;
        for license in message.licenses {
            if license.package_id.is_none() || !matches!(license.license_type, Some(0..=7)) {
                malformed = true;
                continue;
            }
            let Some(package) = license.package_id.filter(|id| *id != 0) else {
                continue;
            };
            let Some(until) = active_until(owner, &license, now) else {
                continue;
            };
            // A second grant can outlive a trial on the very same package.
            active
                .entry(package)
                .and_modify(|end| *end = (*end).max(until))
                .or_insert(until);
            // ELicenseType::SinglePurchase only. Reject any flags (including
            // expired, pending, cancelled, borrowed and non-permanent), usage
            // limits and scheduled transitions. Never infer a future expiry
            // from the most recent refresh of a cached list.
            if license.owner_id == Some(owner as u32)
                && license.license_type == Some(1)
                && license.flags.unwrap_or_default() == 0
                && license.minute_limit.unwrap_or_default() == 0
                && license.initial_period.unwrap_or_default() == 0
                && license.renewal_period.unwrap_or_default() == 0
                && matches!(license.time_next_process, None | Some(0 | u32::MAX))
            {
                result.direct.insert(package);
                if let Some(token) = license.access_token.filter(|&token| token != 0) {
                    result.access.insert(package, token);
                }
            }
        }
        if malformed && active.is_empty() {
            return None;
        }
        for (package, until) in active {
            result.packages.push(package);
            if until != u32::MAX {
                result.deadlines.entry(until).or_default().push(package);
            }
        }
        Some(result)
    }

    pub fn package_token(&self, owner: u64, package: u32) -> Option<u64> {
        if self.owner != owner || !self.direct.contains(&package) {
            return None;
        }
        self.access.get(&package).copied()
    }

    pub fn same_grants(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.packages == other.packages
            && self.direct == other.direct
            && self.deadlines == other.deadlines
    }

    pub fn confirms_catalog(&self, catalog: &steam_cm_protocol::pics::OwnedInventory) -> bool {
        self.packages.is_empty() || !catalog.games.is_empty() || catalog.complete
    }

    pub fn recheck_after(&self) -> Option<Duration> {
        let (&next, _) = self.deadlines.first_key_value()?;
        Some(Duration::from_secs(u64::from(next)).saturating_sub(unix_time()))
    }

    pub fn refresh(&mut self) -> bool {
        self.expire_at(unix_time().as_secs())
    }

    fn expire_at(&mut self, now: u64) -> bool {
        let mut expired = HashSet::new();
        while self
            .deadlines
            .first_key_value()
            .is_some_and(|(&at, _)| u64::from(at) <= now)
        {
            expired.extend(self.deadlines.pop_first().unwrap().1);
        }
        if expired.is_empty() {
            return false;
        }
        self.packages.retain(|p| !expired.contains(p));
        self.direct.retain(|p| !expired.contains(p));
        self.access.retain(|p, _| !expired.contains(p));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_cm_protocol::pics::{parse_app_with_parent, parse_package_members};

    const OWNER: u64 = 0x0110_0001_0000_0007;

    fn purchased(package: u32) -> License {
        License {
            owner_id: Some(OWNER as u32),
            package_id: Some(package),
            license_type: Some(1),
            flags: Some(0),
            ..Default::default()
        }
    }

    fn snapshot(licenses: Vec<License>) -> Licenses {
        Licenses::from_message(
            OWNER,
            CMsgClientLicenseList {
                eresult: Some(1),
                licenses,
            },
        )
        .unwrap()
    }

    #[test]
    fn package_lookup_uses_only_this_owners_live_direct_grants() {
        let issued = |package| License {
            access_token: Some(987654321),
            ..purchased(package)
        };
        let current = snapshot(vec![
            issued(11),
            License {
                owner_id: Some(8),
                ..issued(12)
            },
            License {
                owner_id: None,
                ..issued(13)
            },
            License {
                flags: Some(EXPIRED),
                ..issued(14)
            },
            License {
                flags: Some(BORROWED),
                ..issued(15)
            },
            License {
                minute_limit: Some(90),
                ..issued(16)
            },
            License {
                access_token: Some(0),
                ..issued(17)
            },
            purchased(18),
        ]);
        assert_eq!(current.package_token(OWNER, 11), Some(987654321));
        assert_eq!(current.package_token(OWNER + 1, 11), None);
        for id in 12..=19 {
            assert_eq!(current.package_token(OWNER, id), None);
        }
        assert!(!format!("{current:?}").contains("987654321"));
        let renewed = snapshot(vec![issued(11)]);
        let replaced = snapshot(vec![purchased(11)]);
        assert!(renewed.same_grants(&replaced));
        assert_eq!(replaced.package_token(OWNER, 11), None);
        assert!(!current.same_grants(&renewed));
    }

    #[test]
    fn inventory_requires_personal_permanent_unrestricted_grants() {
        let current = snapshot(vec![
            purchased(11),
            purchased(11),
            purchased(0),
            License {
                owner_id: Some(8),
                ..purchased(12)
            },
            License {
                owner_id: None,
                ..purchased(13)
            },
            License {
                flags: Some(8),
                ..purchased(14)
            },
            License {
                license_type: Some(3),
                ..purchased(15)
            },
            License {
                license_type: None,
                ..purchased(16)
            },
            License {
                minute_limit: Some(60),
                minutes_used: Some(60),
                ..purchased(17)
            },
            License {
                renewal_period: Some(1),
                ..purchased(18)
            },
            License {
                time_next_process: Some(1),
                ..purchased(19)
            },
            License {
                initial_period: Some(30),
                ..purchased(20)
            },
        ]);
        assert_eq!(current.direct, HashSet::from([11]));
        assert_eq!(current.packages, [11, 13, 15, 18, 20]);
    }

    #[test]
    fn personal_grants_change_even_when_playable_packages_do_not() {
        let loan_and_trial = snapshot(vec![
            License {
                owner_id: Some(8),
                flags: Some(BORROWED),
                ..purchased(11)
            },
            License {
                minute_limit: Some(60),
                ..purchased(12)
            },
        ]);
        let personal = snapshot(vec![purchased(11), purchased(12)]);
        assert_eq!(loan_and_trial.packages, personal.packages);
        assert!(loan_and_trial.direct.is_empty());
        assert_eq!(personal.direct, HashSet::from([11, 12]));
        assert_ne!(loan_and_trial, personal);
    }

    #[test]
    fn inventory_revocation_changes_snapshot_even_with_same_package_id() {
        let before = snapshot(vec![purchased(99)]);
        let after = snapshot(vec![License {
            flags: Some(8),
            ..purchased(99)
        }]);
        assert_eq!(before.packages, [99]);
        assert!(after.packages.is_empty());
        assert_ne!(before, after);
        assert!(after.direct.is_empty());
        assert!(snapshot(vec![]).direct.is_empty());
    }

    #[test]
    fn inventory_rejects_inactive_base_packages_before_pics() {
        for flag in [
            RENEWAL_FAILED,
            PENDING,
            EXPIRED,
            CANCELLED_BY_USER,
            CANCELLED_BY_ADMIN,
            FRAUD_LOCK,
            NOT_ACTIVATED,
            PENDING_REFUND,
            CANCELLED_BY_PARTNER,
        ] {
            let result = snapshot(vec![License {
                flags: Some(flag | 0x80000),
                ..purchased(99)
            }]);
            assert!(result.packages.is_empty(), "inactive flag {flag:#x}");
            assert!(result.direct.is_empty());
        }
        assert!(
            snapshot(vec![License {
                license_type: Some(0),
                ..purchased(99)
            }])
            .packages
            .is_empty()
        );
        assert_eq!(
            snapshot(vec![
                License {
                    flags: Some(EXPIRED),
                    ..purchased(99)
                },
                purchased(99)
            ])
            .packages,
            [99]
        );
    }

    #[test]
    fn inventory_retains_active_temporary_access_without_permanent_dlc() {
        let current = snapshot(vec![
            License {
                owner_id: Some(8),
                flags: Some(BORROWED),
                ..purchased(1)
            },
            License {
                flags: Some(0x80000),
                ..purchased(2)
            },
            License {
                license_type: Some(2),
                minute_limit: Some(60),
                minutes_used: Some(59),
                ..purchased(3)
            },
            License {
                license_type: Some(2),
                minute_limit: Some(60),
                minutes_used: Some(60),
                ..purchased(4)
            },
            License {
                license_type: Some(5),
                minute_limit: Some(60),
                minutes_used: Some(61),
                ..purchased(5)
            },
            License {
                flags: Some(BORROWED | EXPIRED),
                ..purchased(6)
            },
            License {
                flags: Some(0x200),
                ..purchased(7)
            }, // region restriction expired
        ]);
        assert_eq!(current.packages, [1, 2, 3, 5, 7]);
        assert!(current.direct.is_empty());
    }

    #[test]
    fn inventory_deadlines_expire_once_and_never_erase_a_parallel_grant() {
        let timed = |id, until| License {
            flags: Some(0x80000),
            time_next_process: Some(until),
            ..purchased(id)
        };
        let subscription = |id, until| License {
            flags: Some(CANCELLED_BY_USER),
            license_type: Some(3),
            time_next_process: Some(until),
            ..purchased(id)
        };
        let mut current = Licenses::at(
            OWNER,
            CMsgClientLicenseList {
                eresult: Some(1),
                licenses: vec![
                    timed(1, 105),
                    timed(1, 120),
                    timed(2, 99),
                    timed(3, 105),
                    purchased(3),
                    subscription(4, 110),
                    subscription(5, 100),
                ],
            },
            100,
        )
        .unwrap();
        assert_eq!(current.packages, [1, 3, 4]);
        assert!(!current.expire_at(105));
        assert!(current.expire_at(110));
        assert_eq!(current.packages, [1, 3]);
        assert!(!current.expire_at(110));
        assert!(current.expire_at(120));
        assert_eq!(current.packages, [3]);
        assert_eq!(current.direct, HashSet::from([3]));
        assert!(current.recheck_after().is_none());
    }

    #[test]
    fn inventory_distinguishes_confirmed_dlc_only_catalog_from_network_failure() {
        let active = snapshot(vec![purchased(7)]);
        let mut catalog = steam_cm_protocol::pics::OwnedInventory::default();
        assert!(!active.confirms_catalog(&catalog));
        catalog.complete = true;
        assert!(active.confirms_catalog(&catalog));
        assert!(snapshot(vec![]).confirms_catalog(&Default::default()));
        assert!(
            Licenses::from_message(
                OWNER,
                CMsgClientLicenseList {
                    eresult: Some(1),
                    licenses: vec![License::default()],
                }
            )
            .is_none()
        );
    }

    #[test]
    fn inventory_vendor_does_not_promote_nested_package_metadata_to_game_grants() {
        let members = b"\x00pkg\0\x02packageid\0\x07\0\0\0\x00appids\0\x020\0\x2a\0\0\0\x08\x00other\0\x00appids\0\x020\0\x2b\0\0\0\x08\x08\x08";
        assert_eq!(parse_package_members(7, members), Some(vec![42]));
        assert_eq!(parse_package_members(8, members), None);
        assert_eq!(
            parse_package_members(7, b"\x00pkg\0\x00appids\0\x08\x08"),
            Some(vec![])
        );
        assert_eq!(parse_package_members(7, b"\x00pkg\0\x08"), None);
        assert_eq!(parse_package_members(7, b"\x00pkg\0\x00appids\0\x02"), None);
    }

    #[test]
    fn inventory_vendor_dlc_parent_must_be_explicit_and_unambiguous() {
        let parse = |common: &str, extra: &str| {
            let data = format!(
                r#""appinfo" {{ "appid" "101" "common" {{ {common} }} "extended" {{ {extra} }} }}"#
            );
            parse_app_with_parent(101, data.as_bytes()).unwrap().1
        };
        let child = r#""type" "DLC" "parent" "42""#;
        let extra = r#""dlcforappid" "42""#;
        assert_eq!(parse(child, ""), Some(42));
        assert_eq!(parse(r#""type" "dlc""#, extra), Some(42));
        assert_eq!(parse(child, extra), Some(42));
        assert_eq!(parse(child, r#""dlcforappid" "43""#), None);
        assert_eq!(parse(r#""type" "game" "parent" "42""#, extra), None);
        assert_eq!(parse(r#""type" "DLC""#, r#""listofdlc" "42""#), None);
        assert_eq!(parse(r#""type" "DLC" "parent" "101""#, ""), None);
        assert!(
            parse_app_with_parent(
                102,
                br#""appid" "101" "common" { "type" "dlc" "parent" "42" }"#
            )
            .is_none()
        );
    }

    #[test]
    fn inventory_vendor_binary_appinfo_matches_the_text_parent() {
        let data = b"\x00appinfo\x00\x00common\x00\x01type\x00DLC\x00\x02parent\x00\x2a\x00\x00\x00\x08\x08";
        assert_eq!(parse_app_with_parent(101, data).unwrap().1, Some(42));
    }
}
