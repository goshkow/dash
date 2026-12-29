# steam-cm-protocol 0.4.1

DASH uses the [LargeModGames crate published on crates.io](https://crates.io/crates/steam-cm-protocol/0.4.1), from [upstream commit 878cc7d](https://github.com/LargeModGames/steam-cm-protocol/tree/878cc7d0c2e458d238dcb54800b947b95665c97f). The upstream MIT license is in [LICENSE](LICENSE).

DASH adds `EMsg::ClientMMSInviteToLobby = 6621` to the closed enum in [src/emsg.rs](src/emsg.rs). The numeric value follows [Steam’s client message definitions](https://github.com/SteamDatabase/Protobufs/blob/master/steam/enums_clientserver.proto). DASH defines the [invitation message](https://github.com/SteamDatabase/Protobufs/blob/master/steam/steammessages_clientserver_mms.proto) in its own CM client and uses the existing authenticated transport.

The enum also includes the free license request and response (5572 and 5573). DASH sends only a user-confirmed AppID for the selected Steam account. The personal inventory maps each game to its eligible package IDs so that shared or temporary access cannot confirm a permanent grant.

DASH also exposes [the PICS appinfo parser](src/pics.rs) for anonymous update checks and carries the optional `depots/branches/public/buildid` through [the owned catalog](src/library.rs) into each [profile game](src/friends.rs). Both text and binary KeyValues are supported. The owned catalog ignores app IDs outside the requested batch.

[The inventory path](src/pics.rs) now resolves DLC separately during the authenticated catalog pass. It checks package and app IDs against the requested batches and uses only direct package `appids` entries for DLC grants. Both the DLC and its parent must belong to eligible packages supplied by the caller. The DLC's `common.parent` and `extended.dlcforappid` must agree when both are present. Parsing a relationship on its own does not grant access.

The directory contains the original manifest, build script, Rust and protobuf sources, and license. This note also supplies the crate documentation included by `src/lib.rs`. Upstream test fixtures, lockfiles and generated build output are omitted. From the DASH workspace, run `cargo test --locked --offline -p dash-cm --lib inventory` to exercise the vendored text and binary DLC parsers and the account-specific license filter with synthetic data. This avoids the missing upstream achievements fixture required by the original full vendor unit suite.
