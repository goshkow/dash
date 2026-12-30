#![cfg_attr(
    all(not(debug_assertions), not(feature = "previews")),
    windows_subsystem = "windows"
)]

mod account_guard;
mod accounts;
mod achievements;
mod agreements;
mod art;
mod artwork;
mod shortcut;
mod article;
mod article_data;
mod captures;
mod cart;
mod cloud;
mod cloud_copy;
mod community;
mod console;
mod controls;
mod couch;
mod curation;
mod discussions;
mod epic_product;
mod epic_recommendations;
mod epic_social;
mod extras;
mod free_license;
mod gamepad;
mod guides;
mod incoming;
mod install;
#[cfg(any(not(feature = "previews"), test))]
mod instance;
mod inventory;
mod library;
mod messenger;
mod native;
mod overlay;
mod product;
mod product_data;
mod product_friends;
mod profile;
mod review_feed;
mod reviews;
mod runtime;
mod social_actions;
mod steam_data;
mod storefront;
mod studio;
mod update;
mod video;
mod voice;
mod wishlist;
mod workshop;
use studio::*;
mod fixtures;
mod model;
mod view;
use fixtures::FRIENDS;
use gpui::{prelude::*, *};
use gpui_platform_windows::WindowsPlatform;
use model::*;
use std::{rc::Rc, time::Instant};
use view::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Games,
    Shop,
    Wishlist,
    Reviews(u32),
    Extras(u32),
    Article,
    Community(u32),
    Contribution(u32),
    Awards(usize),
    Cloud(usize),
    Captures(usize),
    Inventory,
    Friends,
    Settings,
    Storage,
    Downloads,
    Sale(Store),
    Showcase,
    SteamProfile,
    EpicProfile,
    EpicFriend(social_actions::FriendVisit),
    Stats,
    Game(usize),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    Artwork,
    Connect(Store),
    Account,
    Players,
    SignOut(Store),
    Balances,
    Cart,
    Owners(usize),
    CancelDownload,
    InstallDisk(usize),
    Components(usize),
    Choose(usize, bool),
    Profile,
    SteamMini,
    Settings,
    Filters,
    Hidden,
    Context(usize),
    Remove(usize, u64),
    Add,
    Friend(usize),
    Social(crate::social_actions::View),
    Manage(usize),
    GameFolders(usize),
    Move(usize),
    Delete(usize),
    Play(usize),
    Albums(usize),
    FolderContents(usize),
    NewShelf,
    Trophy(usize, usize),
    Notice,
    SteamSetup,
    UpdatePolicy,
    Languages(install::language::Scope),
    Sources(usize),
    LaunchOptions(install::play::Scope),
    Prices(usize),
    FreeLicense(u64),
    None,
}
#[derive(Clone, Copy)]
enum Action {
    Artwork(artwork::Edit),
    Launch(install::play::Scope, install::play::Edit),
    AppUpdate,
    Ui(Cmd),
    Go(Page),
    Back,
    Show(Popup),
    Dismiss,
    Slide(usize),
    HomeTab(HomeTab),
    ScrollTo(f32),
    ChooseGame(f32),
    Favorite(usize),
    Search,
    Clear,
    Add,
    Source(Option<Store>),
    List,
    Sort,
    Installed,
    Disk(char),
    Move(usize, char),
    Delete(usize),
    TopNav,
    FeedArticle(usize),
    Extras(crate::extras::Action),
    Community(u32, crate::community::Action),
    ReadOriginal,
    RetryArticle,
    AwardFilter(usize),
    FeedPage(usize, isize),
    ToggleBrowser,
    ToggleLibraryNews,
    ToggleTint,
    ToggleMotion,
    Suggest,
    FilterFriends(Option<Store>),
    Run(usize),
    StoreFilter(Option<Store>),
}
use crate::Action as A;
use Page as P;
use Popup as D;
type Cx<'a> = Context<'a, Launcher>;

struct Launcher {
    demo: bool,
    studio: Studio,
    rt: runtime::Runtime,
    social: social_actions::State,
    console: console::Controls,
    games: Vec<Game>,
    page: Page,
    popup: Popup,
    agreement: Option<agreements::Dialog>,
    agreement_checks: agreements::Checks,
    history: Vec<(Page, f32, Option<[f32; 4]>)>,
    focus: FocusHandle,
    slide: usize,
    query: String,
    store_query: String,
    input: String,
    editing: bool,
    select_all: bool,
    filter: Option<Store>,
    friends_filter: Option<Store>,
    friend_search: Option<FriendSearch>,
    friend_return: Option<FriendSearch>,
    artwork: artwork::Editor,
    play_draft: Option<install::play::Draft>,
    shop_filter: Option<Store>,
    installed: bool,
    list: bool,
    sort: usize,
    disk: char,
    region: library::Region,
    tint: bool,
    motion: bool,
    suggestion: usize,
    scroll: f32,
    target: f32,
    limit: f32,
    rail: view::scroll::Rail,
    rim_pending: bool,
    last_frame: Instant,
    recent_art: Vec<&'static str>,
    start: Instant,
    timing: bool,
    first: bool,
    ready: bool,
    #[cfg(feature = "previews")]
    snapshot: Option<String>,
}

impl Launcher {
    #[cfg(feature = "previews")]
    fn preview_friend_party(&mut self) {
        let sessions = [
            ("cs2", 48),
            ("cyberpunk", 32),
            ("cs2", 67),
            ("deadlock", 25),
            ("witcher", 120),
            ("cs2", 14),
        ];
        for (person, (key, minutes)) in self.rt.contacts.iter_mut().zip(sessions) {
            person.availability = Availability::Online;
            person.game = key.into();
            person.app = if person.store == Store::Steam {
                steam_data::app_id(key)
            } else {
                0
            };
            person.minutes = minutes;
        }
        // The extra rows use initials instead of looking up profile photos.
        for (name, store, availability) in [
            ("Соня", Store::Steam, Availability::Online),
            ("Rune", Store::Epic, Availability::Online),
            ("Atlas", Store::Steam, Availability::Offline),
        ] {
            self.rt.contacts.push(Contact {
                id: 0,
                name: name.into(),
                store,
                availability,
                avatar: String::new(),
                app: 0,
                game: String::new(),
                photo_url: String::new(),
                linked_steam: None,
                detail: String::new(),
                minutes: 0,
                played: Default::default(),
                last_played: Default::default(),
            });
        }
    }

    #[cfg(feature = "previews")]
    fn preview_epic_install_game(&mut self) -> usize {
        let i = self.index("alan-wake");
        let g = &mut self.games[i];
        g.store = Store::Epic;
        g.title = "Fortnite".into();
        g.stamp = library::now();
        g.drive = '-';
        g.owned = true;
        g.steam = 0;
        g.trophies = None;
        g.time = 0;
        g.key=crate::art::remote("epic-fortnite".into(),[
            "https://cdn2.unrealengine.com/fnbr-42-00-c7s4-hacking-egs-launcher-blade-1200x1600-1200x1600-0138e7df7bb0.jpg",
            "https://cdn2.unrealengine.com/fnbr-42-00-c7s4-hacking-logo-egs-launcher-blade-2560x1440-2560x1440-00f5395fc1e7.jpg",
            "https://cdn2.unrealengine.com/24br-s24-egs-launcher-logo-350x100-350x100-b63249f937d9.png"
        ].map(String::from));
        self.rt.prefs.top_nav = true;
        i
    }
    fn new(focus: FocusHandle, start: Instant) -> Self {
        Self {
            demo: cfg!(test)
                || cfg!(feature = "previews") && !std::env::args().any(|a| a.starts_with("real")),
            games: fixtures::library(),
            studio: Studio::default(),
            rt: runtime::Runtime::default(),
            social: Default::default(),
            console: Default::default(),
            page: P::Home,
            popup: D::None,
            agreement: None,
            agreement_checks: Default::default(),
            history: vec![],
            focus,
            slide: 0,
            query: String::new(),
            store_query: String::new(),
            input: String::new(),
            editing: false,
            select_all: false,
            filter: None,
            friends_filter: None,
            friend_search: None,
            friend_return: None,
            artwork: artwork::Editor::default(),
            play_draft: None,
            shop_filter: None,
            installed: false,
            list: false,
            sort: 0,
            disk: '*',
            region: Default::default(),
            tint: true,
            motion: true,
            suggestion: 0,
            scroll: 0.,
            target: 0.,
            limit: 0.,
            rail: Default::default(),
            rim_pending: false,
            last_frame: start,
            recent_art: vec![],
            start,
            timing: std::env::args().any(|a| a == "--measure"),
            first: true,
            ready: false,
            // A test filter is not a request to render a preview scene.
            #[cfg(all(feature = "previews", test))]
            snapshot: None,
            #[cfg(all(feature = "previews", not(test)))]
            snapshot: std::env::args().nth(1).filter(|s| {
                matches!(
                    s.as_str(),
                    "home"
                        | "patches"
                        | "shop-showcase"
                        | "compact-shop-showcase"
                        | "shop-topics"
                        | "compact-shop-topics"
                        | "shop-deals"
                        | "shop-top"
                        | "shop-free"
                        | "docs-library"
                        | "docs-shop"
                        | "credits"
                        | "flight-icon"
                        | "transfer-game"
                        | "auto-game"
                        | "artwork" | "artwork-logo" | "artwork-grid" | "artwork-key" | "artwork-search" | "artwork-icon" | "compact-artwork"
                        | "launch-options"
                        | "launch-variants"
                        | "compact-launch-options"
                        | "launch-epic"
                        | "compact-launch-epic"
                        | "launch-languages"
                        | "compact-auto-game"
                        | "game-language"
                        | "compact-game-language"
                        | "compact-transfer"
                        | "transfer-wait"
                        | "flight-home"
                        | "flight-library"
                        | "flight-return"
                        | "flight-store"
                        | "upper"
                        | "compact-upper"
                        | "upper-account"
                        | "glass"
                        | "glass-game"
                        | "glass-dock"
                        | "library-news"
                        | "home-news"
                        | "compact-home-news"
                        | "friends-shelf"
                        | "home-gift"
                        | "topics"
                        | "shelf"
                        | "home-epic"
                        | "home-loved"
                        | "home-lower"
                        | "home-friends"
                        | "compact-home"
                        | "product"
                        | "buy-choice"
                        | "real"
                        | "real-storage"
                        | "real-library"
                        | "real-game"
                        | "real-shop"
                        | "real-friends"
                        | "real-stats"
                        | "store2"
                        | "store3"
                        | "library"
                        | "menu"
                        | "game-menu"
                        | "game-properties"
                        | "cyberpunk"
                        | "dbd"
                        | "witcher"
                        | "cs2"
                        | "cs2-dock"
                        | "witcher-dock"
                        | "compact-list"
                        | "compact-store"
                        | "compact-offers"
                        | "wash"
                        | "deadlock"
                        | "disks"
                        | "epic-components"
                        | "compact-epic-components"
                        | "epic-components-loading"
                        | "epic-components-error"
                        | "epic-components-partial"
                        | "epic-components-lowspace"
                        | "epic-components-change"
                        | "epic-components-changed"
                        | "compact-epic-components-changed"
                        | "epic-components-properties"
                        | "compact-epic-components-properties"
                        | "localstats"
                        | "gtav"
                        | "players"
                        | "cart"
                        | "compact-cart"
                        | "loading"
                        | "balances"
                        | "owners"
                        | "console-quick"
                        | "compact-console-quick"
                        | "console-store"
                        | "compact-console-store"
                        | "console-store-preview"
                        | "compact-console-store-preview"
                        | "console-game"
                        | "compact-console-game"
                        | "ps-console-game"
                        | "console-library"
                        | "compact-console-library"
                        | "console-friends"
                        | "compact-console-friends"
                        | "console-downloads"
                        | "compact-console-downloads"
                        | "console-detail"
                        | "compact-console-detail"
                        | "console-personal"
                        | "compact-console-personal"
                        | "couch-folders"
                        | "compact-couch-folders"
                        | "couch-folder"
                        | "compact-couch-folder"
                        | "couch-splash"
                        | "couch-splash-open"
                        | "couch-splash-local"
                        | "couch-sort"
                        | "compact-couch-sort"
                        | "console-store-enter"
                        | "compact-console-store-enter"
                        | "console-store-return"
                        | "compact-console-store-return"
                        | "console-store-deals"
                        | "compact-console-store-deals"
                        | "console-controls"
                        | "compact-console-controls"
                        | "console-settings"
                        | "compact-console-settings"
                        | "console-schedule"
                        | "console-languages"
                        | "console-chats"
                        | "console-identities"
                        | "console-launch"
                        | "console-components"
                        | "compact-console-components"
                        | "console-components-loading"
                        | "console-components-error"
                        | "compact-console-launch"
                        | "console-launch-languages"
                        | "console-launch-steam"
                        | "console-launch-input"
                        | "compact-console-launch-input"
                        | "console-game-menu"
                        | "console-editions"
                        | "console-approve"
                        | "console-cart"
                        | "compact-console-editions"
                        | "compact-console-cart"
                        | "download-console-detail"
                        | "compact-download-console-detail"
                        | "download-console-home"
                        | "download-console-library"
                        | "couch"
                        | "compact-couch"
                        | "couch-product"
                        | "compact-couch-product"
                        | "couch-gallery"
                        | "couch-trailer"
                        | "compact-couch-trailer"
                        | "messenger"
                        | "messenger-epic"
                        | "messenger-epic-find"
                        | "messenger-find"
                        | "messenger-reactions"
                        | "messenger-voice"
                        | "messenger-call"
                        | "messenger-incoming"
                        | "home-incoming"
                        | "overlay-incoming"
                        | "couch-incoming"
                        | "overlay"
                        | "overlay-time"
                        | "overlay-guides"
                        | "overlay-guide"
                        | "overlay-captures"
                        | "overlay-capture-item"
                        | "overlay-captures-empty"
                        | "overlay-captures-saved"
                        | "overlay-captures-error"
                        | "overlay-captures-busy"
                        | "overlay-chat"
                        | "overlay-invite"
                        | "overlay-join"
                        | "overlay-epic-chat"
                        | "overlay-epic-consent"
                        | "overlay-search"
                        | "overlay-alert"
                        | "overlay-epic-awards"
                        | "overlay-notes"
                        | "overlay-downloads"
                        | "overlay-awards"
                        | "store-check"
                        | "compact-store-check"
                        | "welcome"
                        | "compact-welcome"
                        | "welcome-password"
                        | "compact-welcome-password"
                        | "welcome-guard"
                        | "welcome-mail"
                        | "welcome-browser"
                        | "welcome-steam"
                        | "welcome-epic"
                        | "welcome-error"
                        | "pending-product"
                        | "compact-pending-product"
                        | "product-v2"
                        | "price-trends"
                        | "compact-price-trends"
                        | "epic-addons"
                        | "compact-epic-addons"
                        | "epic-editions"
                        | "compact-epic-editions"
                        | "compact-product"
                        | "settings"
                        | "compact-accounts"
                        | "accounts-screen"
                        | "options"
                        | "controls-prefs"
                        | "compact-controls-prefs"
                        | "in-game-prefs"
                        | "compact-in-game-prefs"
                        | "chat-prefs"
                        | "compact-chat-prefs"
                        | "library-prefs"
                        | "payment-prefs"
                        | "compact-library-prefs"
                        | "compact-payment-prefs"
                        | "compact-options"
                        | "queue-prefs"
                        | "compact-queue-prefs"
                        | "update-policy"
                        | "compact-update-policy"
                        | "schedule"
                        | "compact-schedule"
                        | "filters"
                        | "chart"
                        | "filegame"
                        | "related"
                        | "tracking"
                        | "compact-tracking"
                        | "tracking-verify"
                        | "tracking-external"
                        | "compact-tracking-external"
                        | "tracking-mixed"
                        | "tracking-idle"
                        | "tracking-history"
                        | "compact-tracking-history"
                        | "tracking-schedule"
                        | "compact-tracking-side"
                        | "tracking-paused"
                        | "tracking-stalled"
                        | "downloads"
                        | "showcase"
                        | "compact-showcase"
                        | "profile-steam"
                        | "compact-profile-steam"
                        | "profile-badges"
                        | "compact-profile-badges"
                        | "profile-games"
                        | "compact-profile-games"
                        | "profile-activity"
                        | "compact-profile-activity"
                        | "profile-reviews"
                        | "compact-profile-reviews"
                        | "profile-guides"
                        | "compact-profile-guides"
                        | "profile-guide"
                        | "compact-profile-guide"
                        | "profile-photos"
                        | "compact-profile-photos"
                        | "profile-photo"
                        | "compact-profile-photo"
                        | "profile-epic"
                        | "compact-profile-epic"
                        | "profile-mini"
                        | "friend-profile"
                        | "friend-private"
                        | "compact-friend-profile"
                        | "profile-edit"
                        | "compact-profile-edit"
                        | "wardrobe"
                        | "compact-wardrobe"
                        | "wardrobe-remove"
                        | "compact-wardrobe-remove"
                        | "mini-profile"
                        | "compact-mini-profile"
                        | "reviews"
                        | "compact-reviews"
                        | "reviews-filters"
                        | "compact-reviews-filters"
                        | "compact-article"
                        | "community"
                        | "compact-community"
                        | "guides"
                        | "compact-guides"
                        | "guide"
                        | "compact-guide"
                        | "workshop"
                        | "workshop-recent"
                        | "workshop-empty"
                        | "compact-workshop"
                        | "workshop-item"
                        | "compact-workshop-item"
                        | "agreement"
                        | "compact-agreement"
                        | "agreement-next"
                        | "agreement-loading"
                        | "agreement-error"
                        | "workshop-confirm"
                        | "compact-workshop-confirm"
                        | "workshop-following"
                        | "compact-workshop-following"
                        | "workshop-subscribed"
                        | "compact-workshop-subscribed"
                        | "workshop-status-error"
                        | "compact-workshop-status-error"
                        | "forum"
                        | "topic"
                        | "compact-topic"
                        | "couch-search"
                        | "couch-store-search"
                        | "compact-couch-store-search"
                        | "couch-chat"
                        | "compact-couch-chat"
                        | "couch-chat-epic"
                        | "compact-couch-chat-epic"
                        | "couch-chat-consent"
                        | "epic-awards"
                        | "compact-epic-awards"
                        | "couch-wishes"
                        | "compact-couch-wishes"
                        | "couch-dlc"
                        | "compact-couch-dlc"
                        | "couch-dlc-empty"
                        | "compact-couch-dlc-empty"
                        | "couch-photos"
                        | "compact-couch-photos"
                        | "couch-photo"
                        | "compact-couch-photo"
                        | "couch-photos-empty"
                        | "compact-couch-photos-empty"
                        | "couch-epic-awards"
                        | "couch-awards"
                        | "compact-couch-awards"
                        | "couch-awards-secret"
                        | "captures"
                        | "capture-item"
                        | "captures-empty"
                        | "captures-offline"
                        | "compact-captures"
                        | "compact-capture-item"
                        | "compact-captures-empty"
                        | "captures-epic"
                        | "compact-captures-epic"
                        | "captures-loading"
                        | "compact-captures-loading"
                        | "inventory"
                        | "inventory-item"
                        | "inventory-empty"
                        | "compact-inventory"
                        | "compact-inventory-item"
                        | "inventory-offline"
                        | "epic-alias"
                        | "compact-epic-alias"
                        | "steam-alias"
                        | "compact-steam-alias"
                        | "steam-friend"
                        | "compact-steam-friend"
                        | "epic-friend"
                        | "compact-epic-friend"
                        | "claim"
                        | "compact-claim"
                        | "epic-claim"
                        | "compact-epic-claim"
                        | "claim-done"
                        | "couch-claim"
                        | "compact-couch-claim"
                        | "compact-couch-search"
                        | "article"
                        | "extras"
                        | "compact-extras"
                        | "extras-owned"
                        | "awards"
                        | "compact-awards"
                        | "awards-owned"
                        | "cloud"
                        | "compact-cloud"
                        | "cloud-archive"
                        | "compact-cloud-archive"
                        | "cloud-copy"
                        | "compact-cloud-copy"
                        | "cloud-empty"
                        | "cloud-owners"
                        | "mixed-cloud"
                        | "epic-cloud"
                        | "compact-epic-cloud"
                        | "cloud-restore"
                        | "compact-cloud-restore"
                        | "epic-cloud-restore"
                        | "compact-epic-cloud-restore"
                        | "cloud-game"
                        | "compact-cloud-game"
                        | "wishlist"
                        | "mixed-wishes"
                        | "compact-mixed-wishes"
                        | "lookup"
                        | "dual"
                        | "deals"
                        | "epicdeals"
                        | "campaign"
                        | "personal"
                        | "tops"
                        | "categories"
                        | "scrolltest"
                        | "picks-mixed"
                        | "picks-epic"
                        | "picks-steam"
                        | "compact-picks"
                        | "picks-shelf"
                        | "compact-picks-shelf"
                        | "storelive"
                        | "chart-mid"
                        | "chart-edge"
                        | "offers-mid"
                        | "offers2"
                        | "football"
                        | "offers"
                        | "fortnite"
                        | "game"
                        | "local"
                        | "shop"
                        | "marks"
                        | "compact-marks"
                        | "storage"
                        | "compact-storage"
                        | "friends"
                        | "friends-find"
                        | "friends-playing"
                        | "compact-friends-playing"
                        | "library-search"
                        | "library-folder-search"
                        | "compact-library-search"
                        | "search-filters"
                        | "compact-search-filters"
                        | "stats"
                        | "add"
                        | "compact"
                        | "blur"
                        | "folder-list"
                        | "folder-editor"
                        | "compact-folder-editor"
                        | "list"
                        | "discover"
                        | "kcd"
                        | "sticky"
                        | "shelves"
                        | "tilt"
                        | "morph"
                        | "recommend"
                ) || s
                    .strip_prefix("release-")
                    .is_some_and(|n| n.parse::<usize>().is_ok_and(|v| v < 10))
            }),
        }
    }

    fn index(&self, key: &str) -> usize {
        self.games
            .iter()
            .position(|g| g.key == key)
            .expect("fixture id")
    }
    fn current(&self) -> usize {
        if let Some(ids) = self.rt.home_frame.as_ref().filter(|v| !v.is_empty()) {
            return ids[self.slide % ids.len()];
        }
        let ids = self.featured();
        ids[self.slide % ids.len()]
    }
    fn usage(&self, drive: char) -> u32 {
        if !self.demo {
            return ((self
                .games
                .iter()
                .map(|g| library::bytes(g, drive))
                .sum::<u64>()
                + library::GB / 2)
                / library::GB) as u32;
        }
        self.games
            .iter()
            .filter(|g| g.owned && g.installed() && (drive == '*' || g.drive == drive))
            .map(|g| g.gb)
            .sum()
    }
    fn goto(&mut self, page: Page) {
        if page == P::SteamProfile && self.rt.steam.id.is_none()
            || page == P::EpicProfile && self.rt.egs.library.is_none()
        {
            self.popup = D::Players;
            return;
        }
        self.rt.accounts.chosen = None;
        self.rt.accounts.pending_install = None;
        self.rt.accounts.remember = true;
        if let P::Game(i) | P::Awards(i) | P::Cloud(i) | P::Captures(i) = page {
            if self.games.get(i).is_none_or(|g| self.hidden(g)) {
                return;
            }
        }
        self.remember_friend_search(page);
        self.leave_profile(page);
        self.remember_store_focus(page);

        if self.page != page && matches!(self.page, P::Captures(_)) {
            self.rt.captures.clear();
        } else if self.page != page && self.page == P::Inventory {
            self.rt.inventory.clear();
        } else if self.page != page && matches!(self.page, P::Cloud(_)) {
            self.rt.cloud.clear();
        } else if self.page != page {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push((self.page, self.scroll, None));
        }
        if matches!(page, P::Awards(_)) {
            self.studio.award_filter = 0;
        }
        if matches!(page, P::Sale(_)) {
            self.studio.discount = 0;
            self.studio.sale_sort = 0;
        }
        if matches!(page, P::Games) {
            self.query.clear();
            self.filter = None;
            self.installed = false;
        }
        self.studio.cancel_motion();
        self.studio.rearrange = false;
        if page == P::Games {
            self.studio.only_favorites = false;
        }
        if page == P::Home
            && (self.rt.own_steam_activity()
                || !self.rt.playing.is_empty()
                || !self.rt.external_games.is_empty())
        {
            self.slide = 0;
            self.studio.home_tab = HomeTab::Recent;
        }
        self.studio.media_zoom = false;
        if page != P::Article {
            self.studio.reset_product();
        }
        self.studio.media_prev = 0;
        self.studio.media_fade = 1.;
        if matches!(self.page, P::Showcase | P::SteamProfile) && page != self.page {
            self.rt.decorations.close_editor();
        }
        self.page = page;
        self.reconcile_workshop();
        if matches!(page, P::Downloads | P::Game(_)) {
            self.wake_transfers();
        }
        self.popup = D::None;
        self.editing = false;
        self.friend_search = None;
        self.scroll = 0.;
        self.target = 0.;
    }
    fn act(&mut self, action: A, cx: &mut Cx) {
        if let Some(dialog) = &self.agreement {
            if matches!(action, A::Dismiss | A::Back) {
                self.agreement_action(dialog.ticket, agreements::Action::Decline, cx);
            }
            return;
        }
        self.rt.updater.activity();
        if self.popup == D::Artwork {
            match action {
                A::Artwork(edit) => self.edit_artwork(edit,cx),
                A::Back => self.edit_artwork(artwork::Edit::Back,cx),
                A::Dismiss => self.edit_artwork(artwork::Edit::Close,cx),
                _ => {}
            }
            return;
        }
        if matches!(self.popup, D::FreeLicense(_))
            && matches!(action, A::Dismiss | A::Back)
            && self.rt.claim.stage == free_license::Stage::Checking
        {
            self.rt.claim.clear();
        }
        if matches!(
            self.popup,
            D::Owners(_) | D::InstallDisk(_) | D::Components(_) | D::Choose(..)
        ) && matches!(action, A::Dismiss | A::Back)
        {
            self.rt.accounts.pending_install = None;
            self.rt.accounts.chosen = None;
            self.rt.accounts.remember = true;
            self.studio.page_choice = None;
        }
        self.select_all = false;
        if matches!(self.popup, D::Context(_) | D::Account) && !matches!(action, A::Back) {
            self.popup = D::None;
        }
        if self.editor_open() && self.popup == D::None {
            let dest = match action {
                A::Go(p) => Some(p),
                A::Show(D::Settings) => Some(P::Settings),
                _ => None,
            };
            if let Some(page) = dest {
                if self.wardrobe_back() && self.wardrobe_open() {
                    cx.notify();
                    return;
                }
                self.navigate_editor(profile::editor::Destination::Page(page), false, cx);
                return;
            }
        }
        // Let the profile editor resolve its draft before selecting a game.
        if !self.demo && self.choose_game_page(action) {
            cx.notify();
            return;
        }
        if !self.demo {
            match action {
                A::Show(D::Add) => {
                    self.rt.picked = None;
                    self.rt.error.clear();
                }
                A::Add => {
                    self.add_local(cx);
                    self.update_page(cx);
                    cx.notify();
                    return;
                }
                A::Show(D::Delete(i)) => {
                    if let Some(key) = self.removal_key(i) {
                        self.popup = D::Remove(i, key);
                    } else {
                        self.notice("Игра или путь изменились. Выберите игру ещё раз.");
                    }
                    cx.notify();
                    return;
                }
                A::Show(D::Move(i)) => {
                    if !self.games[i].installed() {
                        self.execute(i, cx);
                    } else if self.games[i].store != Store::Local
                        && !self.destinations(i).is_empty()
                    {
                        self.popup = D::InstallDisk(i);
                    } else {
                        self.popup = D::Sources(i);
                    }
                    cx.notify();
                    return;
                }
                A::Run(i) => {
                    // Playing from Home should not navigate. Source/owner choice and
                    // agreements are handled by the same pipeline as the library.
                    self.play_or_wait(i, cx);
                    cx.notify();
                    return;
                }
                A::Move(..) | A::Delete(_) => return,
                _ => {}
            }
        }
        match action {
            A::Go(p)
                if matches!(self.page, P::Game(_))
                    && self.popup == D::None
                    && self.history.last().is_some_and(|(previous, _, anchor)| {
                        // Reduced motion skips the artwork anchor but the
                        // store still owns the collection and scroll offset.
                        *previous == p && (p == P::Shop || anchor.is_some())
                    }) =>
            {
                self.go_back()
            }
            A::Artwork(edit) => self.edit_artwork(edit, cx),
            A::Launch(scope, edit) => self.edit_play(scope, edit, cx),
            A::Go(p) => self.goto(p),
            A::AppUpdate => self.rt.updater.request(),
            A::Ui(cmd) => self.command(cmd, cx),
            A::Back => {
                if self.popup != D::None {
                    self.popup = D::None;
                } else if self.cloud_review_back(cx)
                    || self.profile_gallery_back()
                    || self.profile_shelf_back()
                {
                    cx.notify();
                } else if matches!(self.page, P::Captures(_)) && self.capture_zoomed() {
                    self.captures_action(captures::gallery::Action::Close, cx);
                } else if self.page == P::Inventory && self.inventory_back() {
                    cx.notify();
                } else if self.page == P::Showcase && (self.wardrobe_back() || self.editor_back(cx))
                {
                    cx.notify();
                } else if self.rt.video.fullscreen {
                    self.control_video(video::Control::Fullscreen, cx);
                } else if self.studio.media_zoom {
                    self.studio.media_zoom = false;
                } else if self.studio.rearrange {
                    self.studio.rearrange = false;
                } else if self.page == P::Shop && self.back_store_view(cx) {
                    // This stays on the same route, before global navigation.
                } else if self.page == P::Friends && self.friend_search.is_some() {
                    self.friend_search = None;
                    self.editing = false;
                    self.scroll = 0.;
                    self.target = 0.;
                } else if self.editing || (!self.query.is_empty() && matches!(self.page, P::Games))
                {
                    self.query.clear();
                    self.editing = false;
                } else if !self.resume_couch_page(cx) {
                    self.go_back();
                }
            }
            A::Show(D::Cart) => self.open_cart(cx),
            A::Show(D::Settings) => self.goto(P::Settings),
            A::Show(d) => {
                if d == D::NewShelf {
                    self.studio.create_for = None;
                }
                if d == D::Balances {
                    self.refresh_epic_wallets(cx);
                }
                self.popup = d;
                self.editing = false;
                if matches!(d, D::Add | D::NewShelf) {
                    self.input.clear()
                }
            }
            A::Dismiss => self.popup = D::None,
            A::ScrollTo(y) | A::ChooseGame(y) => {
                if matches!(action, A::ChooseGame(_)) {
                    self.suggestion = self.suggestion.wrapping_add(1);
                    self.rt.recommendations.get_mut().take();
                }
                self.target = y.clamp(0., self.limit);
                if !self.motion {
                    self.scroll = self.target;
                }
            }
            A::HomeTab(tab) => {
                if tab != self.studio.home_tab {
                    let previous = self.current();
                    self.studio.home_tab = tab;
                    self.studio.home_motion = Default::default();
                    self.slide = 0;
                    self.studio.tab_enter = if self.motion { 0. } else { 1. };
                    self.studio.banner_dir = 1.;
                    self.studio.banner =
                        (self.motion && previous != self.current()).then_some((previous, 0.));
                }
            }
            A::Slide(i) => {
                let ids = self.featured();
                let previous = ids[self.slide % ids.len()];
                self.studio.banner_dir = if i == self.slide + ids.len() - 1 && ids.len() > 2
                    || (i < self.slide && self.slide - i <= ids.len() / 2)
                {
                    -1.
                } else {
                    1.
                };
                let cols = view::home::columns(self.studio.hero[2]);
                let start = |i: usize| view::home::first_card(i, cols, ids.len()) as f32;
                let next = i % ids.len();
                let step = start(next) - start(self.slide % ids.len());
                if step.abs() > cols as f32 {
                    self.studio.home_motion = Default::default();
                    if self.motion {
                        self.studio.tab_enter = 0.;
                    }
                } else {
                    self.studio.home_motion.shift(step, self.motion);
                }
                self.studio.rim = if self.motion && next.abs_diff(self.slide) < cols {
                    self.studio.rim + self.slide as f32 - next as f32
                } else {
                    0.
                };
                self.slide = next;
                if self.motion && previous != ids[self.slide] {
                    self.studio.banner = Some((previous, 0.));
                }
            }
            A::Favorite(i) => self.games[i].favorite = !self.games[i].favorite,
            A::Search if self.page == P::Friends => self.focus_friend_search(None),
            A::Clear if self.page == P::Friends && self.popup == D::None => {
                self.clear_friend_query()
            }
            A::Search => {
                if self.motion {
                    self.studio.tab_enter = 0.;
                }
                if self.page == P::Shop {
                    self.focus_store_search(cx);
                }
                if !matches!(self.page, P::Games | P::Shop) {
                    self.goto(P::Games)
                }
                self.studio.rearrange = false;
                self.editing = true;
                self.select_all = true
            }
            A::Clear => {
                if matches!(self.popup, D::Add | D::NewShelf) {
                    self.input.clear()
                } else if self.page == P::Shop {
                    self.editing = true;
                    self.store_query.clear();
                    self.studio.search_filters = Default::default();
                    self.lookup(cx);
                } else {
                    self.query.clear();
                    self.editing = true;
                }
            }
            A::Source(f) => self.filter = f,
            A::FilterFriends(f) => self.friends_filter = f,
            A::StoreFilter(f) => {
                self.rt.shop_index.take();
                self.studio.filter_enter = if self.motion && f != self.shop_filter {
                    0.
                } else {
                    1.
                };
                self.studio.deals_motion = Default::default();
                self.shop_filter = f;
                self.studio.deals_page = 0;
            }
            A::List => {
                self.list = !self.list;
                self.studio.rearrange = false;
            }
            A::Sort => self.sort = (self.sort + 1) % 3,
            A::Installed => self.installed = !self.installed,
            A::Disk(d) => {
                self.disk = d;
                self.studio.disk_item = None;
            }
            A::Move(i, d) => {
                if self.disk_info(d)[2] < self.games[i].gb {
                    return;
                }
                self.games[i].drive = d;
                self.studio.disk_item = Some(i);
                if self.page == P::Storage {
                    self.target = 0.;
                }
                self.disk = d;
                self.popup = D::None;
            }
            A::Delete(i) => {
                self.games[i].drive = '-';
                self.studio.disk_item = None;
                self.popup = D::None;
            }
            A::ToggleMotion => self.motion = !self.motion,
            A::FeedPage(index, step) => {
                self.studio.news_motion.shift(step as f32, self.motion);
                self.studio.news_cursor = index;
            }
            A::Extras(action) => self.extra_action(action, cx),
            A::Community(id, action) => self.community_action(id, action, cx),
            A::ReadOriginal => self.open_original(cx),
            A::RetryArticle => self.retry_article(cx),
            A::AwardFilter(filter) => {
                if filter < 3
                    && matches!(self.page, P::Awards(_))
                    && self.studio.award_filter != filter
                {
                    self.studio.award_filter = filter;
                    self.target = 0.;
                    self.scroll = 0.;
                }
            }
            A::FeedArticle(i) => {
                if let Some(story) = self
                    .games
                    .get(i)
                    .filter(|g| self.public_game(g))
                    .and_then(|g| self.rt.feed.get(&g.uid))
                {
                    let game = &self.games[i];
                    let app = if story.link.starts_with("https://store.epicgames.com/") {
                        0
                    } else {
                        self.stores(i).0
                    };
                    self.rt.article_source = Some(game.uid.clone());
                    self.read_article(app, story.clone(), cx);
                }
            }
            A::ToggleBrowser => self.rt.prefs.hide_browser = !self.rt.prefs.hide_browser,
            A::ToggleLibraryNews => {
                self.rt.prefs.hide_library_news = !self.rt.prefs.hide_library_news
            }
            A::TopNav => {
                self.rt.prefs.top_nav = !self.rt.prefs.top_nav;
                self.studio.flight = None;
                self.studio.article_turn = None;
            }
            A::ToggleTint => self.tint = !self.tint,
            A::Suggest => self.suggestion = self.suggestion.wrapping_add(1),
            A::Run(i) => {
                self.popup = if self.games[i].installed() {
                    D::Play(i)
                } else {
                    D::Move(i)
                };
            }
            A::Add => {
                if self.input.trim().is_empty() {
                    return;
                }
                let id = if let Some(i) = best_match(&self.games, &self.input) {
                    if !self.games[i].owned {
                        let g = &mut self.games[i];
                        g.owned = true;
                        g.store = Store::Local;
                        g.drive = 'D';
                        g.trophies = None;
                    }
                    i
                } else {
                    self.games.push(Game::new(
                        "custom",
                        self.input.trim(),
                        Store::Local,
                        (0, 0),
                        0,
                        'D',
                        "Нет запусков",
                        None,
                        0x545454,
                    ));
                    let id = self.games.len() - 1;
                    for shelf in &mut self.studio.shelves {
                        if shelf.special > 0 {
                            shelf.items.push(id)
                        }
                    }
                    id
                };
                self.goto(P::Game(id));
            }
        }
        if matches!(
            action,
            A::Source(_)
                | A::Search
                | A::Clear
                | A::FilterFriends(_)
                | A::Disk(_)
                | A::Installed
                | A::List
                | A::Sort
        ) {
            self.scroll = 0.;
            self.target = 0.;
        }
        if matches!(
            action,
            A::Favorite(_)
                | A::List
                | A::TopNav
                | A::ToggleBrowser
                | A::ToggleLibraryNews
                | A::ToggleTint
                | A::ToggleMotion
                | A::Ui(
                    Cmd::StartPage(_)
                        | Cmd::Create
                        | Cmd::Collapse(_)
                        | Cmd::FoldAll(_)
                        | Cmd::ChangeView
                        | Cmd::Member(..)
                        | Cmd::MoveShelf(..)
                        | Cmd::Primary(..)
                )
        ) {
            self.save();
        }
        self.update_page(cx);
        cx.notify();
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Cx) {
        self.rt.updater.activity();
        if self.agreement.is_some() {
            if !event.is_held
                || matches!(
                    event.keystroke.key.as_str(),
                    "up" | "down" | "pageup" | "pagedown"
                )
            {
                self.agreement_key(&event.keystroke.key, cx);
            }
            return;
        }
        if self.popup == D::Artwork {
            self.artwork_key(event, cx);
            return;
        }
        if self.rt.couch.active && self.rt.prefs.overlay_shortcut.matches(&event.keystroke) {
            if !event.is_held {
                self.rt.couch.keyboard = true;
                self.toggle_quick_panel(cx);
            }
            return;
        }
        if self.rt.couch.active && self.quick_open() {
            if let Some(button) = gamepad::keyboard(&event.keystroke.key) {
                if !event.is_held
                    || matches!(
                        button,
                        gamepad::Button::Up
                            | gamepad::Button::Down
                            | gamepad::Button::Left
                            | gamepad::Button::Right
                    )
                {
                    self.rt.couch.keyboard = true;
                    self.quick_pad(button, cx);
                }
            }
            return;
        }
        if self.rt.couch.active && self.incoming_key(event, cx) {
            return;
        }
        self.reconcile_friend_search();
        let key = &event.keystroke;
        if key.key == "f11" && !event.is_held {
            self.toggle_couch(cx);
            return;
        }
        if self.rt.couch.active {
            self.couch_key(event, cx);
            return;
        }
        if let D::LaunchOptions(scope) = self.popup {
            self.play_key(scope, event, cx);
            return;
        }
        if matches!(self.popup, D::Social(_)) && self.social_key(event, cx) {
            return;
        }
        if self.popup == D::None
            && matches!(self.page, P::Captures(_))
            && self.captures_key(event, window, cx)
        {
            return;
        }
        if self.workshop_key(event, cx) {
            return;
        }
        if self.page == P::Inventory && self.popup == D::None && self.inventory_key(event, cx) {
            return;
        }
        if self.profile_key(event, cx) {
            return;
        }
        let ctrl = key.modifiers.control;
        let typing = matches!(self.popup, D::Add | D::NewShelf) || self.editing;
        match key.key.as_str() {
            "escape" => {
                if window.is_fullscreen()
                    && !self.couch_page_open()
                    && self.popup == D::None
                    && self.friend_search.is_none()
                {
                    window.toggle_fullscreen()
                } else {
                    self.act(A::Back, cx)
                }
            }
            "f5" if matches!(self.popup, D::None | D::Profile) && !typing => self.sync(cx),
            "enter" if key.modifiers.alt => window.toggle_fullscreen(),
            "k" | "f" if ctrl && self.popup == D::None => self.act(A::Search, cx),
            "enter" if self.popup == D::NewShelf => self.act(A::Ui(Cmd::Create), cx),
            "enter" if self.popup == D::Add => self.act(A::Add, cx),
            "tab" if self.page == P::Friends && self.popup == D::None
                && !ctrl && !key.modifiers.alt && !key.modifiers.platform =>
            {
                self.blur_friend_search();
                if key.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                cx.stop_propagation();
                cx.notify();
            }
            _ if self.editing && self.page == P::Friends => self.edit_friend_search(key, cx),
            "enter" if self.editing && self.page == P::Shop => {
                self.editing = false;
                cx.notify();
            }
            "enter" if self.editing => {
                if let Some(&id) = self.results().first() {
                    self.act(A::Go(P::Game(id)), cx)
                }
            }
            "a" if typing && ctrl => {
                self.select_all = true;
                cx.notify();
            }
            _ if typing => {
                let text = if matches!(self.popup, D::Add | D::NewShelf) {
                    &mut self.input
                } else {
                    self.target = 0.;
                    if self.page == P::Shop {
                        &mut self.store_query
                    } else {
                        &mut self.query
                    }
                };
                let value = match key.key.as_str() {
                    "backspace" | "delete" => {
                        if self.select_all || ctrl {
                            text.clear()
                        } else {
                            text.pop();
                        }
                        Some(String::new())
                    }
                    "space" => Some(" ".into()),
                    "v" if ctrl => cx.read_from_clipboard().and_then(|c| c.text()),
                    _ if !ctrl && !key.modifiers.alt => key
                        .key_char
                        .clone()
                        .or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone())),
                    _ => None,
                };
                if let Some(value) = value {
                    if self.select_all {
                        text.clear();
                        self.select_all = false;
                    }
                    text.extend(
                        value
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(64usize.saturating_sub(text.chars().count())),
                    );
                    if self.editing && self.page == P::Shop {
                        self.lookup(cx);
                    }
                    cx.notify();
                }
            }
            _ if self.popup != D::None => {}
            "left" | "right" if self.page == P::Shop && self.studio.explore.is_some() => {
                if let Some(next) = self.adjacent_store_page(key.key == "right") {
                    self.act(A::Ui(Cmd::ExplorePage(next)), cx);
                }
            }
            "left" | "right" if self.page == P::Shop && !self.in_store_search() => {
                let n = self.spotlights().len().max(1);
                let step = if key.key == "right" { 1 } else { n - 1 };
                self.act(
                    A::Ui(Cmd::Spotlight((self.studio.spotlight + step) % n)),
                    cx,
                )
            }
            "left" | "right" if self.page == P::Home => self.act(
                A::Slide(
                    self.slide
                        + if key.key == "right" {
                            1
                        } else {
                            self.featured().len() - 1
                        },
                ),
                cx,
            ),
            "backspace" => self.act(A::Back, cx),
            "down" | "up" | "pageup" | "pagedown" | "home" | "end" => {
                self.studio.hover = None;
                let to = match key.key.as_str() {
                    "down" => self.target + 100.,
                    "up" => self.target - 100.,
                    "pageup" => self.target - f32::from(window.viewport_size().height) * 0.85,
                    "pagedown" => self.target + f32::from(window.viewport_size().height) * 0.85,
                    "home" => 0.,
                    _ => self.limit,
                };
                self.target = to.clamp(0., self.limit);
                cx.notify();
            }
            _ => {}
        }
    }

    fn keep_recent(&mut self, window: &mut Window, cx: &mut Cx) {
        let (i, store) = match self.page {
            P::Home => (self.current(), false),
            P::Shop => match self.spotlight() {
                Some(i) => (i, true),
                None => return,
            },
            P::Game(i) => (i, self.on_store_product(i)),
            _ => return,
        };
        let Some(g) = self.games.get(i) else { return };
        let (hero, logo) = if store {
            (g.key, g.key)
        } else {
            (
                g.library_art(art::Kind::Hero),
                g.library_art(art::Kind::Logo),
            )
        };
        self.remember_art(hero, window, cx);
        if logo != hero {
            self.remember_art(logo, window, cx);
        }
    }

    fn remember_art(&mut self, key: &'static str, window: &mut Window, cx: &mut Cx) {
        if key == "custom" || self.recent_art.last() == Some(&key) {
            return;
        }
        self.recent_art.retain(|&k| k != key);
        self.recent_art.push(key);
        // A personalized banner and logo may have distinct asset keys.
        let limit = if self.rt.prefs.artwork.is_empty() {
            3
        } else {
            6
        };
        while self.recent_art.len() > limit {
            art::evict(self.recent_art.remove(0), window, cx);
        }
    }
}

#[cfg(feature = "previews")]
static SCROLL_STEP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// GPUI refreshes the window on activation. Hidden preview windows never take focus.
fn allow_loading_frames(window: &Window) -> bool {
    window.is_window_active() || cfg!(feature = "previews")
}

impl Render for Launcher {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        if self.rt.background_games.closing() && !w.is_visible() {
            return div().size_full().track_focus(&self.focus);
        }
        if self.timing && self.first {
            let start = self.start;
            w.on_next_frame(move |_, _| {
                println!("First frame: {} ms", start.elapsed().as_millis())
            });
            self.first = false;
        }
        if !matches!(self.page,P::Captures(i) if self.captures_valid(i))
            && !self.couch_photos_valid()
        {
            crate::captures::clear(w, cx);
        }
        self.reconcile_inventory();
        self.reconcile_components();
        self.reconcile_workshop();
        self.reconcile_workshop_search();
        self.reconcile_friend_search();
        self.reconcile_artwork(w, cx);
        self.reconcile_play();
        self.reconcile_steam_mini();
        if self.page != P::Inventory || self.rt.inventory.items.is_empty() {
            art::clear_item_images(w, cx);
        }
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        #[cfg(feature = "previews")]
        if self
            .snapshot
            .as_ref()
            .is_some_and(|name| name.starts_with("overlay"))
        {
            return div()
                .size_full()
                .child(crate::overlay::preview(self, w, cx));
        }
        #[cfg(feature = "previews")]
        if matches!(
            self.snapshot.as_deref(),
            Some(
                "messenger"
                    | "messenger-find"
                    | "messenger-epic"
                    | "messenger-epic-find"
                    | "messenger-reactions"
                    | "messenger-voice"
                    | "messenger-call"
                    | "messenger-incoming"
            )
        ) {
            return div().size_full().child(crate::messenger::preview(self, cx));
        }
        self.reconcile_agreement();
        if self.rt.login.active() || self.needs_welcome() || self.changing_profile() {
            if self.rt.couch.active {
                self.toggle_couch(cx);
            }
            self.rt.editorial_active = false;
            self.rt.editorial_video.clear(cx);
            if !self.keep_couch_window() {
                self.restore_console_window(w);
            }
            let screen = if self.rt.login.active() {
                self.login_view(width, height, cx)
            } else if self.needs_welcome() {
                self.welcome_view(width, height, cx)
            } else {
                self.profile_wait_view(width, height, cx)
            };
            return screen.when(!w.is_fullscreen(), |d| {
                d.child(self.chrome(width, height, 0.))
            });
        }
        self.sync_console(w, cx);
        self.update_profile_motion(w, cx);
        self.rt.editorial_active = w.is_window_active()
            && self.motion
            && !self.rt.couch.active
            && matches!(self.page,P::Game(i) if self.on_store_product(i))
            && !self.studio.media_zoom
            && !self.rt.video.fullscreen;
        if !self.rt.editorial_active {
            self.rt.editorial_video.clear(cx);
        }
        if self.rt.couch.active {
            self.prepare_couch(w, cx);
            return div()
                .relative()
                .size_full()
                .overflow_hidden()
                .bg(rgb(BG))
                .font_family("Segoe UI")
                .text_color(rgb(WHITE))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key))
                .capture_any_mouse_down(cx.listener(|me, _, _, cx| me.unfocus_call(cx)))
                .child(self.couch_view(width, height, cx))
                .children(self.message_banner(width, height, w, cx))
                .children(self.voice_banner(width, 92., cx))
                .when(self.agreement.is_some(), |root| {
                    root.child(self.agreement_view(width, height, cx))
                });
        }
        let screen_h = height;
        let upper = self.rt.prefs.top_nav;
        let top = if upper { view::TOP_NAV } else { 0. };
        let height = screen_h - top;
        let side = if !upper || (self.page == P::Games && !self.rt.prefs.hide_browser) {
            sidebar_width(width)
        } else {
            0.
        };
        self.studio.inset = [side, top];
        self.studio.page_width = width - side;
        self.studio.pad = self.route_padding(self.page, width - side);
        let now = Instant::now();
        let frame = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.advance_scroll(frame.min(0.026), w);
        self.studio.hero =
            view::home::hero_bounds(width - side - 2. * self.studio.pad, height, self.scroll);
        #[cfg(feature = "previews")]
        if self.snapshot.as_deref() == Some("tilt") {
            let (_, cw, between) = view::home::grid(self.studio.hero[2], height);
            let x = self.studio.pad + cw + between;
            let y = self.studio.hero[1] + self.studio.hero[3] + view::home::shelf_gap(height);
            self.studio.pointer = (x + cw * 0.91, y + cw * 0.12);
            self.studio.hover = Some((2, y.round() as usize, x, y, cw));
        }
        if self.page == P::Home && !self.rt.loading {
            self.rt.home_frame = Some(self.home_ids(self.studio.home_tab, library::now()));
        }
        // Cap the slow highlight independently of the display refresh rate.
        if self.motion
            && self.page == P::Home
            && self.popup == D::None
            && self
                .rt
                .home_frame
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
            && w.is_window_active()
            && !self.rim_pending
            && !cfg!(feature = "previews")
            && self.studio.hero[1]
                + self.studio.hero[3]
                + view::home::shelf_gap(height)
                + view::home::tile_height(self.studio.hero[2], height)
                > 0.
        {
            self.rim_pending = true;
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(40))
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    app.rim_pending = false;
                    if app.page == P::Home {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if !self.rt.loading {
            self.keep_recent(w, cx);
        }
        self.studio.rearrange = cx.has_active_drag();
        self.advance(frame, w, cx);
        // Transfer meters are static between the queue's sample notifications.
        // Missing network totals during local work do not need a frame loop.
        if self.motion
            && allow_loading_frames(w)
            && (matches!(self.page,P::Game(i) if self.rt.pending_news.contains(&self.games[i].steam))
                || (matches!(self.page, P::Shop | P::Sale(_))
                    && (self.rt.searching || self.rt.shop.as_ref().is_some_and(|s| !s.complete))))
        {
            w.request_animation_frame();
        }
        #[cfg(feature = "previews")]
        if self.snapshot.as_ref().is_some_and(|s| {
            s.ends_with("profile-steam")
                || s.ends_with("price-trends")
                || s.ends_with("epic-editions")
                || s.ends_with("epic-addons")
                || s.ends_with("profile-edit")
                || matches!(
                    s.as_str(),
                    "shop-showcase"
                        | "compact-shop-showcase"
                        | "shop-topics"
                        | "compact-shop-topics"
                        | "shop-deals"
                        | "shop-top"
                        | "shop-free"
                )
        }) || self.rt.shop.as_ref().is_some_and(|p| p.complete)
        {
            if matches!(
                self.snapshot.as_deref(),
                Some("shop-deals" | "shop-showcase" | "compact-shop-showcase")
            ) {
                match std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() {
                    Ok("deals") => {
                        self.studio.deals_page = 1;
                        self.studio.deals_motion.offset = -0.56;
                    }
                    Ok("chart") => {
                        self.studio.chart = 2;
                        self.studio.chart_motion.offset = -0.45;
                    }
                    _ => {}
                }
            }
            let offset = match self.snapshot.as_deref() {
                Some(
                    "shop-showcase"
                    | "compact-shop-showcase"
                    | "shop-topics"
                    | "compact-shop-topics"
                    | "shop-deals"
                    | "shop-top"
                    | "shop-free"
                    | "profile-steam"
                    | "compact-profile-steam"
                    | "profile-edit"
                    | "compact-profile-edit"
                    | "profile-badges"
                    | "compact-profile-badges"
                    | "profile-games"
                    | "compact-profile-games"
                    | "profile-activity"
                    | "compact-profile-activity"
                    | "profile-reviews"
                    | "compact-profile-reviews"
                    | "profile-guides"
                    | "compact-profile-guides"
                    | "profile-guide"
                    | "compact-profile-guide"
                    | "profile-photos"
                    | "compact-profile-photos"
                    | "profile-photo"
                    | "compact-profile-photo",
                ) => std::env::var("DASH_PREVIEW_SCROLL")
                    .ok()
                    .and_then(|v| v.parse().ok()),
                Some("compact-store") => Some(555.),
                Some("shelf") => Some(2480.),
                Some("compact-offers") => Some(1167.),
                Some("personal") => Some(1760.),
                Some("epic-addons" | "compact-epic-addons") => std::env::var("DASH_PREVIEW_SCROLL")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .or(Some(
                        if self.snapshot.as_deref() == Some("compact-epic-addons") {
                            1175.
                        } else {
                            863.
                        },
                    )),
                Some("epic-editions") => Some(640.),
                Some("compact-epic-editions") => std::env::var("DASH_PREVIEW_SCROLL")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .or(Some(1000.)),
                Some("price-trends") => Some(665.),
                Some("compact-price-trends") => Some(530.),
                Some("picks-shelf" | "compact-picks-shelf") => std::env::var("DASH_PREVIEW_SCROLL")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .or(Some(2250.)),
                Some("scrolltest") => {
                    let n = SCROLL_STEP.load(std::sync::atomic::Ordering::Relaxed) % 160;
                    Some(n.min(160 - n) as f32 * 39.)
                }
                Some("chart-mid" | "chart-edge") => {
                    self.studio.chart = 3;
                    self.studio.chart_motion.offset =
                        if self.snapshot.as_deref() == Some("chart-edge") {
                            -0.45
                        } else {
                            -1.5
                        };
                    Some(691.)
                }
                Some("offers-mid") => {
                    self.studio.deals_page = 1;
                    self.studio.deals_motion.offset = -0.5;
                    Some(1307.)
                }
                Some("offers2") => {
                    self.studio.deals_page = 1;
                    Some(1307.)
                }
                Some("storelive") => Some(691.),
                Some("categories") => Some(2280.),
                Some("tops") => Some(2480.),
                Some("offers") => Some(1387.),
                Some("football") => Some(1307.),
                _ => None,
            };
            if let Some(y) = offset {
                // In profile captures use the measured content height for End.
                let y = if y >= 99999. { self.limit } else { y };
                self.scroll = y;
                self.target = y;
            }
        }
        let frame_left = if upper { 0. } else { side };
        let (body, full_h) = if self.rt.loading {
            (
                div()
                    .size_full()
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_color(rgb(WHITE))
                    .child("Читаем библиотеки Steam и Epic Games…"),
                height,
            )
        } else {
            self.composition(width - frame_left, height, cx)
        };
        self.warm_store(w, cx);
        let deck = self.rt.curation.get_mut();
        if std::mem::take(&mut deck.animating) {
            w.request_animation_frame();
        }
        if std::mem::take(&mut deck.dirty) && !self.demo && self.rt.session > 0 && !self.rt.loading
        {
            self.rt.prefs.seen = deck.history.clone();
            self.rt.revision += 1;
            let user = self.rt.profile_key;
            let ticket = library::Prefs::ticket();
            let prefs = self.rt.prefs.clone();
            let write = cx
                .background_executor()
                .spawn(async move { prefs.save_version(user, ticket) });
            cx.spawn(async move |weak, cx| {
                if write.await.is_err() {
                    let _ = weak.update(cx, |app, cx| {
                        if app.rt.user == user {
                            app.notice("Не удалось сохранить историю рекомендаций");
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        self.limit = (full_h - height).max(0.);
        self.target = self.target.clamp(0., self.limit);
        if self.scroll > self.limit {
            self.scroll = self.limit;
            w.request_animation_frame()
        }
        let profile_backdrop = self.steam_profile_backdrop(width, screen_h);
        let clip_body = !upper || profile_backdrop.is_some();
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BG))
            .font_family("Segoe UI")
            .text_color(rgb(WHITE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_rail))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_rail))
            .on_mouse_move(cx.listener(move |me, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button.is_some() {
                    me.rt.updater.activity();
                }
                if me.move_rail(e, height, cx) {
                    return;
                }
                if !me.motion
                    || me.popup != D::None
                    || me.studio.flight.is_some()
                    || me.studio.article_turn.is_some()
                {
                    return;
                }
                let p = (
                    f32::from(e.position.x) - side,
                    f32::from(e.position.y) - top,
                );
                me.studio.pointer = p;
                if me.studio.hover.is_some() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|me, e: &ScrollEvent, _, cx| {
                me.rt.updater.activity();
                if me.popup == D::None {
                    me.studio.hover = None;
                    me.target =
                        (me.target - f32::from(e.delta.pixel_delta(px(36.)).y)).clamp(0., me.limit);
                    cx.notify();
                }
            }))
            .children(profile_backdrop)
            .child(
                rect(frame_left, top, width - frame_left, height)
                    .when(clip_body, |el| el.overflow_hidden())
                    .child(body),
            )
            .child(if upper {
                self.top_navigation(width, cx)
            } else {
                self.sidebar(side, height, cx)
            });
        if let Some(rail) = self.scroll_rail(width, height, frame, w, cx) {
            root = root.child(rail);
        }
        if self.studio.shown_popup != D::None {
            let actual = self.popup;
            self.popup = self.studio.shown_popup;
            let dialog = self
                .popup_view(width, screen_h, cx)
                .opacity(self.popup_opacity());
            self.popup = actual;
            root = root.child(dialog);
            if actual == D::None {
                root = root.child(rect(0., 0., width, height).occlude());
            }
        }
        if !w.is_fullscreen() {
            root = root.child(self.chrome(width, screen_h, side));
        }
        if self.agreement.is_some() {
            root = root.child(self.agreement_view(width, screen_h, cx));
        }
        if self.timing && !self.ready && self.page == P::Home && !self.rt.loading {
            let loaded = |i: usize, kind, window: &mut Window, app: &mut App| {
                let key = self.games[i].library_art(kind);
                key == "custom"
                    || (kind == art::Kind::Logo && !art::has_logo(key))
                    || matches!(window.get_asset::<art::Art>(&(key, kind), app), Some(Ok(_)))
            };
            // A linked account can have no visible games. Custom games and
            // games with a text title render without requesting these assets.
            let empty = !self.games.iter().any(|g| self.public_game(g));
            let id = self.current();
            if empty
                || (loaded(id, art::Kind::Hero, w, cx)
                    && loaded(id, art::Kind::Logo, w, cx)
                    && self
                        .rt
                        .home_frame
                        .iter()
                        .flatten()
                        .take(view::home::columns(self.studio.hero[2]))
                        .all(|&i| loaded(i, art::Kind::Small, w, cx)))
            {
                self.ready = true;
                let start = self.start;
                w.on_next_frame(move |_, _| {
                    let stage = if empty { "Empty home" } else { "Home art" };
                    println!("{stage}: {} ms", start.elapsed().as_millis())
                });
            }
        }
        self.rt.home_frame = None;
        let alert_top = if upper { top + 12. } else { 51. };
        root.children(self.message_banner(width, screen_h, w, cx))
            .children(self.voice_banner(width, alert_top, cx))
    }
}
fn main() -> Result<()> {
    let entry = Instant::now();
    #[cfg(not(feature = "previews"))]
    let play = shortcut::argument(std::env::args_os().skip(1))?;
    let check_library = std::env::args().any(|a| a == "--check-library");
    let measure = std::env::args().any(|a| a == "--measure");
    if measure || (check_library && std::env::var_os("DASH_SCAN_TIMINGS").is_some()) {
        native::report_process_start(entry);
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    // Read-only support diagnostic. No account IDs, paths, auth state or log text.
    #[cfg(not(any(test, feature = "previews")))]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--check-steam-runtime")])
    {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", native::steam_client::runtime_status());
        let _ = out.flush();
        return Ok(());
    }
    // Setup can prepare the client before any account, window or singleton.
    // The installer can close at any point; an abandoned pipe is harmless.
    #[cfg(not(any(test, feature = "previews")))]
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--prepare-steam")])
    {
        use std::io::Write;
        use native::steam_runtime::{SetupIntent, SetupProgress};
        let progress = |stage| {
            let mut out = std::io::stdout().lock();
            let _ = match stage {
                SetupProgress::Packages(n, total) => writeln!(out, "packages {n} {total}"),
                SetupProgress::Bytes(n, total) => writeln!(out, "bytes {n} {total}"),
                SetupProgress::Unpack(n, total) => writeln!(out, "unpack {n} {total}"),
                SetupProgress::Applying => writeln!(out, "applying 0 0"),
            };
            let _ = out.flush();
        };
        let result = native::steam_runtime::ensure_installed_or_updated(
            SetupIntent::ManualUpdate, progress, || Some(()),
        );
        if let Err(message) = result {
            native::log(&format!("Steam setup: {message}"));
            std::process::exit(2);
        }
        return Ok(());
    }
    #[cfg(not(feature = "previews"))]
    {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            native::log(&format!(
                "panic at {place} thread={:?} {}",
                std::thread::current().id(),
                std::backtrace::Backtrace::force_capture()
            ));
            previous(info);
        }));
    }
    if check_library {
        library::scan_summary();
        if std::env::var_os("DASH_SCAN_TIMINGS").is_some() {
            eprintln!("Main_us={}", entry.elapsed().as_micros());
        }
        return Ok(());
    }
    #[cfg(not(feature = "previews"))]
    let Some(_instance) = instance::enter(play)?
    else {
        return Ok(());
    };
    #[derive(Default)]
    struct SteamCleanup {
        #[cfg(not(feature = "previews"))]
        shutdown: std::rc::Rc<instance::Shutdown>,
    }
    impl Drop for SteamCleanup {
        fn drop(&mut self) {
            #[cfg(not(feature = "previews"))]
            self.shutdown.begin();
            native::steam_client::cleanup_on_exit();
        }
    }
    // Drop before _instance. Keep the closing signal alive even after the
    // GPUI event loop has finished and the main window no longer exists.
    let _steam_cleanup = SteamCleanup::default();
    #[cfg(not(feature = "previews"))]
    let shutdown = std::rc::Rc::downgrade(&_steam_cleanup.shutdown);
    #[cfg(not(any(test, feature = "previews")))]
    std::thread::Builder::new()
        .name("dash-steam-recover".into())
        .spawn(native::steam_client::recover_on_startup)
        .ok();
    let start = entry;
    let platform = WindowsPlatform::new(false)?;
    Application::with_platform(Rc::new(platform))
        .with_assets(art::Files)
        .run(move |cx| {
            let screen = cx.primary_display().unwrap().visible_bounds().size;
            let (sw, sh) = (f32::from(screen.width), f32::from(screen.height));
            let size_w = (sw * 0.91).min(1680.);
            let size_h = (sh * 0.92).min(1080.);
            #[cfg(feature = "previews")]
            let (size_w, size_h) = if std::env::args()
                .nth(1)
                .is_some_and(|a| a.starts_with("compact"))
            {
                (960., 660.)
            } else {
                (size_w, size_h)
            };
            #[cfg(feature = "previews")]
            let (size_w, size_h) = match std::env::var("DASH_PREVIEW_VIEWPORT").as_deref() {
                Ok("wide") => (2560., 1080.),
                // Stay under Windows' tracking width at 125% scaling.
                Ok("ultrawide") => (2560., 720.),
                Ok("desktop") => (1920., 1080.),
                Ok("laptop") => (1280., 800.),
                _ => (size_w, size_h),
            };
            let bounds = Bounds::centered(None, size(px(size_w), px(size_h)), cx);
            let options = WindowOptions {
                show: !cfg!(feature = "previews"),
                focus: !cfg!(feature = "previews"),
                titlebar: Some(TitlebarOptions {
                    title: Some("DASH".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_bounds: Some(restore_window(cx).unwrap_or_else(|| {
                    if (size_w < 1220. || size_h < 740.) && !cfg!(feature = "previews") {
                        WindowBounds::Maximized(bounds)
                    } else {
                        WindowBounds::Windowed(bounds)
                    }
                })),
                window_min_size: Some(size(px(920.), px(600.))),
                app_id: Some("DASH.Launcher".into()),
                ..Default::default()
            };
            if measure {
                let timeout = cx
                    .background_executor()
                    .timer(std::time::Duration::from_secs(8));
                cx.spawn(async move |cx| {
                    timeout.await;
                    cx.update(|app| app.quit());
                })
                .detach();
            }
            cx.open_window(options, move |w, cx| {
                let main_id = w.window_handle().window_id();
                cx.on_window_closed(move |cx, id| {
                    if id != main_id {
                        return;
                    }
                    #[cfg(not(feature = "previews"))]
                    if let Some(signal) = shutdown.upgrade() {
                        signal.begin();
                    }
                    #[cfg(not(feature = "previews"))]
                    if native::steam_client::cleanup_pending() {
                        // The normal last-window quit cancels the game watcher.
                        // Let the same watcher finish, without retaining a window
                        // or sending a second command to Steam.
                        cx.set_quit_mode(QuitMode::Explicit);
                        native::log("steam idle: finishing after DASH window closed");
                        cx.spawn(async move |cx| {
                            let start = std::time::Instant::now();
                            while start.elapsed() < instance::SHUTDOWN_GRACE
                                && native::steam_client::cleanup_pending()
                            {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(100))
                                    .await;
                            }
                            native::log(if native::steam_client::cleanup_pending() {
                                "steam idle: window close grace expired"
                            } else {
                                "steam idle: window close cleanup ended"
                            });
                            cx.update(|app| app.quit());
                        }).detach();
                        return;
                    }
                    cx.quit();
                })
                .detach();
                if !cfg!(feature = "previews") {
                    w.on_window_should_close(cx, runtime::game_window::should_close);
                    w.observe_window_visibility(|visibility, window, cx| {
                        if visibility.is_visible() {
                            if let Some(app) = window.root::<Launcher>().flatten() {
                                app.update(cx, |app, cx| {
                                    #[cfg(not(feature = "previews"))]
                                    if instance::parked(app.rt.window_handle) {
                                        instance::finish_restore(app.rt.window_handle);
                                    }
                                    app.rt.background_games.cancel_close();
                                    app.wake_transfers();
                                    cx.notify();
                                });
                                window.refresh();
                            }
                        }
                    })
                    .detach();
                }
                #[cfg(not(feature = "previews"))]
                let requests = instance::mark(w, play);
                // Bounds::centered clips the initial size to the monitor's work area.
                // Restore an explicit preview size on the hidden window after creation.
                #[cfg(feature = "previews")]
                if std::env::args()
                    .nth(1)
                    .is_some_and(|s| s.starts_with("compact"))
                    || matches!(
                        std::env::var("DASH_PREVIEW_VIEWPORT").as_deref(),
                        Ok("wide" | "desktop" | "ultrawide" | "laptop")
                    )
                {
                    w.resize(size(px(size_w), px(size_h)));
                }
                let focus = cx.focus_handle();
                if !cfg!(feature = "previews") {
                    w.focus(&focus, cx);
                }
                #[cfg(feature = "previews")]
                w.spawn(cx, async move |cx| {
                    let name = std::env::args().nth(1).unwrap_or_else(|| "home".into());
                    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        return;
                    }
                    // Hidden-window replay: four sweeps over the same store sections.
                    // Exclude warmup, timers and screenshot encoding from draw timings.
                    let overlay_replay = name.starts_with("overlay")
                        && std::env::var_os("DASH_PREVIEW_OVERLAY_REPLAY").is_some();
                    let replay = name == "scrolltest" || overlay_replay;
                    let force_refresh = !overlay_replay
                        || std::env::var("DASH_PREVIEW_OVERLAY_REPLAY").as_deref() == Ok("drag-uncached");
                    let mut samples = Vec::new();
                    let count: usize = if replay {
                        340
                    } else if matches!(
                        name.as_str(),
                        "lookup"
                            | "picks-mixed"
                            | "console-game"
                            | "compact-console-game"
                            | "ps-console-game"
                            | "picks-epic"
                            | "picks-steam"
                            | "compact-picks"
                            | "picks-shelf"
                            | "compact-picks-shelf"
                            | "topics"
                            | "shelf"
                            | "product"
                            | "buy-choice"
                            | "compact-store"
                            | "compact-offers"
                            | "dual"
                            | "deals"
                            | "epicdeals"
                            | "campaign"
                            | "personal"
                            | "tops"
                            | "categories"
                            | "storelive"
                            | "store-check"
                            | "compact-store-check"
                            | "chart-mid"
                            | "chart-edge"
                            | "offers-mid"
                            | "offers2"
                            | "football"
                            | "offers"
                    ) {
                        58
                    } else if name.contains("workshop")
                        || name.ends_with("guides")
                        || ((name.ends_with("profile-badges") || name.ends_with("profile-reviews"))
                            && std::env::var("DASH_PREVIEW_SHELF").as_deref() == Ok("public"))
                    {
                        60
                    } else if name.starts_with("release-") {
                        26
                    } else if name.starts_with("real") {
                        28
                    } else {
                        10
                    };
                    for step in 0..count {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(if replay && step >= 20 {
                                8
                            } else {
                                150
                            }))
                            .await;
                        let _ = cx.update(|window, app| {
                            if replay {
                                SCROLL_STEP.store(
                                    step.saturating_sub(20),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            }
                            let before = Instant::now();
                            window.simulate_next_frame(app);
                            // An unconditional refresh discards cached views. Real drag
                            // frames are drawn after a Panel notification instead.
                            if force_refresh {
                                window.refresh();
                            }
                            window.draw(app).clear(app);
                            if replay && step >= 20 {
                                samples.push(before.elapsed().as_micros());
                            }
                            if step + 1 == count {
                                if replay {
                                    samples.sort_unstable();
                                    eprintln!(
                                        "{} draw us: n={} p50={} p95={} p99={} max={}",
                                        name,
                                        samples.len(),
                                        samples[160],
                                        samples[304],
                                        samples[316],
                                        samples[319]
                                    );
                                }
                                window
                                    .render_to_image()
                                    .unwrap()
                                    .save(format!("{name}.png"))
                                    .unwrap();
                                app.quit();
                            }
                        });
                    }
                })
                .detach();
                cx.new(|cx| {
                    let mut app = Launcher::new(focus, start);
                    if !cfg!(feature = "previews") {
                        cx.observe_window_activation(w, |me: &mut Launcher, w, cx| {
                            if !w.is_window_active() {
                                me.unfocus_call(cx);
                            } else if me.rt.background_games.closing()
                                && !runtime::game_window::in_background(me.rt.window_handle)
                            {
                                me.rt.background_games.cancel_close();
                            }
                        })
                        .detach();
                        let mut last = None;
                        cx.observe_window_bounds(w, move |_, w, _| {
                            let b = w.window_bounds();
                            let max = matches!(b, WindowBounds::Maximized(_));
                            let (WindowBounds::Windowed(rect) | WindowBounds::Maximized(rect)) = b
                            else {
                                return;
                            };
                            let state = (
                                [
                                    f32::from(rect.origin.x),
                                    f32::from(rect.origin.y),
                                    f32::from(rect.size.width),
                                    f32::from(rect.size.height),
                                ],
                                max,
                            );
                            if state.0[2] >= 918.
                                && state.0[3] >= 598.
                                && state.0[0] > -30000.
                                && last != Some(state)
                            {
                                last = Some(state);
                                let _ = std::fs::create_dir_all(library::data_path());
                                let _ = std::fs::write(
                                    library::data_path().join("window.json"),
                                    serde_json::to_vec(&state).unwrap(),
                                );
                            }
                        })
                        .detach();
                    }
                    if app.demo {
                        app.rt = runtime::Runtime::preview();
                        #[cfg(feature = "previews")]
                        {
                            app.region = library::Region::preview_market();
                            if std::env::var("DASH_PREVIEW_REPAIR").as_deref() == Ok("1") {
                                app.rt.prefs.top_nav = true;
                                let game = &mut app.games[0];
                                let target = Target::Steam(game.steam);
                                let dir = std::path::PathBuf::from("D:/Games/ARC Raiders");
                                game.sources = vec![Launch {
                                    target: target.clone(),
                                    dir: dir.clone(),
                                    bytes: game.gb as u64 * 1024 * 1024 * 1024,
                                }];
                                app.rt.repair.insert((target, dir));
                            }
                            if matches!(
                                app.snapshot.as_deref(),
                                Some(
                                    "home-incoming"
                                        | "messenger-incoming"
                                        | "overlay-incoming"
                                        | "couch-incoming"
                                )
                            ) {
                                if let Some(index) =
                                    app.rt.contacts.iter().position(|f| f.store == Store::Steam)
                                {
                                    app.preview_incoming(index);
                                }
                            }
                        }
                        for (g, recent) in app.games.iter_mut().zip([530, 620, 238, 172, 108]) {
                            g.recent = recent;
                        }
                    } else {
                        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                        if let Ok(handle) = HasWindowHandle::window_handle(w) {
                            if let RawWindowHandle::Win32(win) = handle.as_raw() {
                                app.rt.window_handle = win.hwnd.get();
                            }
                        }
                        app.games = library::catalog();
                        app.startup(cx);
                        #[cfg(not(feature = "previews"))]
                        shortcut::listen(requests, cx);
                        #[cfg(not(feature = "previews"))]
                        if !cfg!(debug_assertions)
                            && !std::env::current_exe().ok().is_some_and(|p| {
                                p.file_stem()
                                    .is_some_and(|s| s.to_string_lossy().ends_with("-local"))
                            })
                            && !std::env::args().any(|a| a == "--measure")
                        {
                            app.rt.updater = update::watch(cx);
                        }
                    }
                    #[cfg(feature = "previews")]
                    if matches!(
                        app.snapshot.as_deref(),
                        Some(
                            "home"
                                | "home-incoming"
                                | "offers"
                                | "tracking"
                                | "compact-tracking"
                                | "tracking-verify"
                                | "tracking-external"
                                | "compact-tracking-external"
                                | "tracking-mixed"
                                | "tracking-idle"
                                | "tracking-history"
                                | "compact-tracking-history"
                                | "tracking-schedule"
                                | "tracking-paused"
                                | "tracking-stalled"
                                | "showcase"
                                | "compact-showcase"
                                | "profile-steam"
                                | "compact-profile-steam"
                                | "profile-badges"
                                | "compact-profile-badges"
                                | "profile-games"
                                | "compact-profile-games"
                                | "profile-activity"
                                | "compact-profile-activity"
                                | "profile-reviews"
                                | "compact-profile-reviews"
                                | "profile-guides"
                                | "compact-profile-guides"
                                | "profile-guide"
                                | "compact-profile-guide"
                                | "profile-photos"
                                | "compact-profile-photos"
                                | "profile-photo"
                                | "compact-profile-photo"
                                | "profile-epic"
                                | "compact-profile-epic"
                                | "profile-mini"
                                | "friend-profile"
                                | "friend-private"
                                | "compact-friend-profile"
                                | "profile-edit"
                                | "compact-profile-edit"
                                | "wardrobe"
                                | "compact-wardrobe"
                                | "wardrobe-remove"
                                | "compact-wardrobe-remove"
                                | "mini-profile"
                                | "compact-mini-profile"
                                | "reviews"
                                | "compact-reviews"
                                | "reviews-filters"
                                | "compact-reviews-filters"
                                | "article"
                                | "compact-article"
                                | "community"
                                | "compact-community"
                                | "guides"
                                | "compact-guides"
                                | "guide"
                                | "compact-guide"
                                | "workshop"
                                | "workshop-recent"
                                | "workshop-empty"
                                | "compact-workshop"
                                | "workshop-item"
                                | "compact-workshop-item"
                                | "agreement"
                                | "compact-agreement"
                                | "agreement-next"
                                | "agreement-loading"
                                | "agreement-error"
                                | "workshop-confirm"
                                | "compact-workshop-confirm"
                                | "workshop-following"
                                | "compact-workshop-following"
                                | "workshop-subscribed"
                                | "compact-workshop-subscribed"
                                | "workshop-status-error"
                                | "compact-workshop-status-error"
                                | "forum"
                                | "topic"
                                | "compact-topic"
                                | "couch-search"
                                | "couch-store-search"
                                | "compact-couch-store-search"
                                | "couch-chat"
                                | "compact-couch-chat"
                                | "couch-chat-epic"
                                | "compact-couch-chat-epic"
                                | "couch-chat-consent"
                                | "epic-awards"
                                | "compact-epic-awards"
                                | "couch-wishes"
                                | "compact-couch-wishes"
                                | "couch-dlc"
                                | "compact-couch-dlc"
                                | "couch-dlc-empty"
                                | "compact-couch-dlc-empty"
                                | "couch-photos"
                                | "compact-couch-photos"
                                | "couch-photo"
                                | "compact-couch-photo"
                                | "couch-photos-empty"
                                | "compact-couch-photos-empty"
                                | "couch-epic-awards"
                                | "couch-awards"
                                | "compact-couch-awards"
                                | "couch-awards-secret"
                                | "captures"
                                | "capture-item"
                                | "captures-empty"
                                | "captures-offline"
                                | "compact-captures"
                                | "compact-capture-item"
                                | "compact-captures-empty"
                                | "captures-epic"
                                | "compact-captures-epic"
                                | "captures-loading"
                                | "compact-captures-loading"
                                | "inventory"
                                | "inventory-item"
                                | "inventory-empty"
                                | "compact-inventory"
                                | "compact-inventory-item"
                                | "inventory-offline"
                                | "epic-alias"
                                | "compact-epic-alias"
                                | "steam-alias"
                                | "compact-steam-alias"
                                | "steam-friend"
                                | "compact-steam-friend"
                                | "epic-friend"
                                | "compact-epic-friend"
                                | "claim"
                                | "compact-claim"
                                | "epic-claim"
                                | "compact-epic-claim"
                                | "claim-done"
                                | "couch-claim"
                                | "compact-couch-claim"
                                | "compact-couch-search"
                                | "extras"
                                | "compact-extras"
                                | "extras-owned"
                                | "awards"
                                | "compact-awards"
                                | "awards-owned"
                                | "cloud"
                                | "compact-cloud"
                                | "cloud-archive"
                                | "compact-cloud-archive"
                                | "cloud-copy"
                                | "compact-cloud-copy"
                                | "cloud-empty"
                                | "cloud-owners"
                                | "mixed-cloud"
                                | "epic-cloud"
                                | "compact-epic-cloud"
                                | "cloud-restore"
                                | "compact-cloud-restore"
                                | "epic-cloud-restore"
                                | "compact-epic-cloud-restore"
                                | "cloud-game"
                                | "compact-cloud-game"
                                | "wishlist"
                                | "mixed-wishes"
                                | "compact-mixed-wishes"
                                | "players"
                                | "cart"
                                | "compact-cart"
                                | "loading"
                                | "balances"
                                | "owners"
                                | "pending-product"
                                | "compact-pending-product"
                                | "welcome"
                                | "welcome-password"
                                | "compact-welcome-password"
                                | "welcome-guard"
                                | "welcome-mail"
                                | "welcome-browser"
                                | "welcome-steam"
                                | "welcome-epic"
                                | "welcome-error"
                                | "compact-welcome"
                                | "store-check"
                                | "compact-store-check"
                                | "product-v2"
                                | "price-trends"
                                | "compact-price-trends"
                                | "epic-addons"
                                | "compact-epic-addons"
                                | "epic-editions"
                                | "compact-epic-editions"
                                | "compact-product"
                                | "settings"
                                | "compact-accounts"
                                | "accounts-screen"
                                | "options"
                                | "controls-prefs"
                                | "compact-controls-prefs"
                                | "in-game-prefs"
                                | "compact-in-game-prefs"
                                | "chat-prefs"
                                | "compact-chat-prefs"
                                | "library-prefs"
                                | "payment-prefs"
                                | "compact-library-prefs"
                                | "compact-payment-prefs"
                                | "compact-options"
                                | "queue-prefs"
                                | "compact-queue-prefs"
                                | "update-policy"
                                | "compact-update-policy"
                                | "schedule"
                                | "compact-schedule"
                        )
                    ) {
                        app.rt.prefs.top_nav = true;
                    }
                    #[cfg(feature = "previews")]
                    match std::env::var("DASH_PREVIEW_PARTY").as_deref() {
                        Ok("games" | "all") if app.demo && matches!(app.snapshot.as_deref(),
                            Some("friends-playing" | "compact-friends-playing")) => app.preview_friend_party(),
                        Ok("1") => {
                            let game = &app.games[0];
                            for contact in app.rt.contacts.iter_mut().take(6) {
                                contact.availability = Availability::Online;
                                contact.game = game.key.to_string();
                                contact.app = game.steam;
                            }
                        }
                        _ => {}
                    }
                    #[cfg(feature = "previews")]
                    if let Ok(mode) = std::env::var("DASH_PREVIEW_ALERT") {
                        app.preview_chat_alert(&mode);
                    }
                    #[cfg(feature = "previews")]
                    if std::env::var("DASH_PREVIEW_STARS").as_deref() == Ok("1") {
                        app.preview_friend_stars(&[0, 1]);
                        app.rt.prefs.top_nav = true;
                    }
                    #[cfg(feature = "previews")]
                    match app.snapshot.as_deref() {
                        Some(
                            "picks-mixed"
                            | "picks-epic"
                            | "picks-steam"
                            | "compact-picks"
                            | "picks-shelf"
                            | "compact-picks-shelf",
                        ) => {
                            let name = app.snapshot.as_deref().unwrap_or_default();
                            app.rt.prefs.top_nav = true;
                            if name == "picks-epic" {
                                app.region.restrict(false, true);
                            } else if name == "picks-steam" {
                                app.region.restrict(true, false);
                            }
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                        }
                        Some("messenger-epic" | "messenger-epic-find") => {
                            // Only the visual fixture models two linked friends.
                            let steam_id = 76561197960265772;
                            if let Some(person) =
                                app.rt.contacts.iter_mut().find(|p| p.store == Store::Steam)
                            {
                                person.id = steam_id;
                            }
                            if let Some(person) =
                                app.rt.contacts.iter_mut().find(|p| p.store == Store::Epic)
                            {
                                person.linked_steam = Some(steam_id);
                            }
                        }
                        Some(
                            "welcome"
                            | "compact-welcome"
                            | "welcome-password"
                            | "compact-welcome-password"
                            | "welcome-guard"
                            | "welcome-mail"
                            | "welcome-browser"
                            | "welcome-steam"
                            | "welcome-epic"
                            | "welcome-error",
                        ) => app.welcome_preview(),
                        Some(
                            "shop-showcase"
                            | "compact-shop-showcase"
                            | "shop-topics"
                            | "compact-shop-topics"
                            | "shop-deals"
                            | "shop-top"
                            | "shop-free",
                        ) => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Shop);
                            app.preview_storefront();
                            app.editing = app
                                .snapshot
                                .as_deref()
                                .is_some_and(|s| s.ends_with("shop-topics"));
                        }
                        Some("pending-product" | "compact-pending-product") => {
                            app.preview_product();
                            let i = app.index("cyberpunk");
                            let key = format!("s-{}", app.games[i].steam);
                            app.rt.product_data.clear();
                            app.rt.epic_products.clear();
                            app.rt.product_loading.insert(key);
                        }
                        Some("console-quick" | "compact-console-quick") => {
                            app.preview_downloads(false);
                            app.toggle_couch(cx);
                            app.toggle_quick_panel(cx);
                        }
                        Some("console-personal" | "compact-console-personal") => {
                            app.preview_couch_product(cx)
                        }
                        Some(
                            "couch-folders"
                            | "compact-couch-folders"
                            | "couch-folder"
                            | "compact-couch-folder"
                            | "couch-splash"
                            | "couch-splash-open"
                            | "couch-splash-local"
                            | "couch-sort"
                            | "compact-couch-sort",
                        ) => app.preview_couch_library(w, cx),
                        Some(
                            "console-store-enter"
                            | "compact-console-store-enter"
                            | "console-store-return"
                            | "compact-console-store-return"
                            | "console-store-deals"
                            | "compact-console-store-deals",
                        ) => app.preview_couch_store_motion(cx),
                        Some(
                            "console-store"
                            | "compact-console-store"
                            | "console-store-preview"
                            | "compact-console-store-preview"
                            | "console-game"
                            | "compact-console-game"
                            | "ps-console-game"
                            | "console-library"
                            | "compact-console-library"
                            | "console-friends"
                            | "compact-console-friends"
                            | "console-downloads"
                            | "compact-console-downloads"
                            | "console-detail"
                            | "compact-console-detail",
                        ) => app.preview_couch_grid(cx),
                        Some(
                            "console-controls"
                            | "compact-console-controls"
                            | "console-settings"
                            | "compact-console-settings"
                            | "console-schedule"
                            | "console-languages"
                            | "console-chats"
                            | "console-identities",
                        ) => app.preview_couch_settings(cx),
                        Some(
                            "console-components"
                            | "compact-console-components"
                            | "console-components-loading"
                            | "console-components-error",
                        ) => app.preview_couch_components(cx),
                        Some(
                            "console-launch"
                            | "compact-console-launch"
                            | "console-launch-languages"
                            | "console-launch-steam"
                            | "console-launch-input"
                            | "compact-console-launch-input"
                            | "console-game-menu",
                        ) => app.preview_couch_launch(cx),
                        Some(
                            "console-editions"
                            | "console-approve"
                            | "console-cart"
                            | "compact-console-editions"
                            | "compact-console-cart",
                        ) => app.preview_couch_checkout(cx),
                        Some(
                            "download-console-detail"
                            | "compact-download-console-detail"
                            | "download-console-home"
                            | "download-console-library",
                        ) => {
                            app.preview_downloads(false);
                            app.preview_couch_grid(cx);
                        }
                        Some("couch" | "couch-incoming") => app.toggle_couch(cx),
                        Some(
                            "couch-product"
                            | "compact-couch-product"
                            | "couch-gallery"
                            | "couch-trailer"
                            | "compact-couch-trailer",
                        ) => app.preview_couch_product(cx),
                        Some("couch-awards" | "compact-couch-awards" | "couch-awards-secret") => {
                            app.preview_couch_awards(cx)
                        }
                        Some(
                            scene @ ("captures"
                            | "capture-item"
                            | "captures-empty"
                            | "captures-offline"
                            | "compact-captures"
                            | "compact-capture-item"
                            | "compact-captures-empty"
                            | "captures-epic"
                            | "compact-captures-epic"
                            | "captures-loading"
                            | "compact-captures-loading"),
                        ) => app.preview_captures(&scene.to_owned(), cx),
                        Some(
                            scene @ ("inventory"
                            | "inventory-item"
                            | "inventory-empty"
                            | "compact-inventory"
                            | "compact-inventory-item"
                            | "inventory-offline"),
                        ) => app.preview_inventory(&scene.to_owned(), cx),
                        Some("epic-awards" | "compact-epic-awards" | "overlay-epic-awards") => {
                            app.preview_epic_awards(cx)
                        }
                        Some(
                            "couch-dlc"
                            | "compact-couch-dlc"
                            | "couch-dlc-empty"
                            | "compact-couch-dlc-empty",
                        ) => app.preview_couch_dlc(cx),
                        Some(
                            "couch-photos"
                            | "compact-couch-photos"
                            | "couch-photo"
                            | "compact-couch-photo"
                            | "couch-photos-empty"
                            | "compact-couch-photos-empty",
                        ) => app.preview_couch_photos(cx),
                        Some("couch-wishes" | "compact-couch-wishes") => {
                            app.preview_couch_wishes(cx)
                        }
                        Some("couch-epic-awards") => app.preview_couch_epic_awards(cx),
                        Some("awards" | "compact-awards" | "overlay-awards" | "overlay") => {
                            app.preview_awards()
                        }
                        Some(
                            "cloud"
                            | "compact-cloud"
                            | "cloud-copy"
                            | "compact-cloud-copy"
                            | "cloud-archive"
                            | "compact-cloud-archive"
                            | "cloud-empty"
                            | "cloud-owners"
                            | "mixed-cloud"
                            | "epic-cloud"
                            | "compact-epic-cloud"
                            | "cloud-restore"
                            | "compact-cloud-restore"
                            | "epic-cloud-restore"
                            | "compact-epic-cloud-restore"
                            | "cloud-game"
                            | "compact-cloud-game",
                        ) => app.preview_cloud(cx),
                        Some(
                            scene @ ("agreement" | "compact-agreement" | "agreement-next"
                            | "agreement-loading" | "agreement-error"),
                        ) => app.preview_agreement(&scene.to_owned()),
                        Some("awards-owned") => {
                            app.sample_players(app.index("arc"), true, cx);
                            app.preview_awards();
                        }
                        Some("extras-owned") => {
                            app.sample_players(app.index("cyberpunk"), false, cx);
                            app.preview_extras();
                        }
                        Some(
                            scene @ ("community"
                            | "compact-community"
                            | "guides"
                            | "compact-guides"
                            | "guide"
                            | "compact-guide"
                            | "workshop"
                            | "workshop-recent"
                            | "workshop-empty"
                            | "compact-workshop"
                            | "workshop-item"
                            | "compact-workshop-item"
                            | "workshop-confirm"
                            | "compact-workshop-confirm"
                            | "workshop-following"
                            | "compact-workshop-following"
                            | "workshop-subscribed"
                            | "compact-workshop-subscribed"
                            | "workshop-status-error"
                            | "compact-workshop-status-error"
                            | "forum"
                            | "topic"
                            | "compact-topic"),
                        ) => app.preview_community(&scene.to_owned(), cx),
                        Some("epic-friend" | "compact-epic-friend") => {
                            app.preview_epic_friend(cx);
                            if std::env::var("DASH_PREVIEW_EPIC_PAGE").as_deref() == Ok("1") {
                                if let D::Friend(i) = app.popup {
                                    app.open_friend_profile(i, cx);
                                }
                            }
                        }
                        Some("steam-alias" | "compact-steam-alias") => {
                            app.preview_steam_alias(true, cx)
                        }
                        Some("steam-friend" | "compact-steam-friend") => {
                            app.preview_steam_alias(false, cx)
                        }
                        Some("epic-alias" | "compact-epic-alias") => {
                            app.preview_epic_friend(cx);
                            app.preview_epic_alias(cx);
                        }
                        Some("epic-claim" | "compact-epic-claim") => {
                            app.preview_epic_claim();
                            app.scroll = if app.snapshot.as_deref() == Some("epic-claim") {
                                383.
                            } else {
                                283.
                            };
                            app.target = app.scroll;
                        }
                        Some(scene @ ("claim" | "compact-claim" | "claim-done")) => {
                            app.preview_claim(scene == "claim-done", cx)
                        }
                        Some("couch-claim" | "compact-couch-claim") => {
                            app.preview_couch_claim(cx);
                        }
                        Some(
                            "couch-chat"
                            | "compact-couch-chat"
                            | "couch-chat-epic"
                            | "compact-couch-chat-epic"
                            | "couch-chat-consent",
                        ) => app.preview_couch_chat(cx),
                        Some("couch-store-search" | "compact-couch-store-search") => {
                            app.preview_couch_store_search(cx);
                        }
                        Some("couch-search" | "compact-couch-search") => {
                            app.preview_couch_search(cx)
                        }
                        Some("extras" | "compact-extras") => app.preview_extras(),
                        Some("article" | "compact-article") => app.preview_article(cx),
                        Some(
                            "reviews"
                            | "compact-reviews"
                            | "reviews-filters"
                            | "compact-reviews-filters",
                        ) => app.preview_reviews(),
                        Some("compact-couch") => {
                            app.toggle_couch(cx);
                            app.couch_tab(crate::couch::Tab::Library, cx);
                        }
                        Some(scene) if scene.starts_with("release-") => {
                            let n = scene[8..].parse::<usize>().unwrap();
                            let chart = library::network::major_releases("ua");
                            let id = chart[n].offer.id;
                            app.rt.shop = Some(library::network::Storefront {
                                region: app.region,
                                chart,
                                complete: true,
                                ..Default::default()
                            });
                            app.open_product(Product::Steam(id));
                        }
                        Some("topics" | "shelf") => {
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.editing = app.snapshot.as_deref() == Some("topics");
                        }
                        Some("home-loved") => app.studio.home_tab = HomeTab::Loved,
                        Some("home-friends") => app.studio.home_tab = HomeTab::Friends,
                        Some("home-lower") => {
                            app.scroll = 760.;
                            app.target = 760.;
                        }
                        Some("product" | "buy-choice") => {
                            let i = app.index("cyberpunk");
                            let g = &mut app.games[i];
                            g.owned = false;
                            g.time = 0;
                            g.last.clear();
                            g.drive = '-';
                            g.trophies = None;
                            g.recent = 0;
                            app.demo = false;
                            // Exercise the same regional shop data as a product opened from search.
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.goto(P::Game(i));
                            app.update_page(cx);
                            if app.snapshot.as_deref() == Some("buy-choice") {
                                app.popup = D::Prices(i);
                            }
                        }
                        Some("library") => app.goto(P::Games),
                        Some(
                            "library-search" | "compact-library-search" | "library-folder-search",
                        ) => {
                            app.rt.prefs.top_nav =
                                app.snapshot.as_deref() != Some("compact-library-search");
                            app.goto(P::Games);
                            app.editing = true;
                            app.query = if app.snapshot.as_deref() == Some("library-folder-search")
                            {
                                "#папка:"
                            } else {
                                "#steam #установлено "
                            }
                            .into();
                        }
                        Some("search-filters" | "compact-search-filters") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Shop);
                            app.preview_store_search();
                            if app.snapshot.as_deref() == Some("search-filters") {
                                app.studio.search_filters =
                                    view::browse::SearchFilters::both_stores();
                            }
                        }
                        Some("game-menu" | "game-properties") => {
                            let i = app.index("cyberpunk");
                            app.rt.prefs.top_nav = true;
                            app.games[i].owned = true;
                            app.games[i].drive = 'C';
                            app.games[i].sources = vec![model::Launch {
                                target: Target::Steam(app.games[i].steam),
                                dir: std::env::temp_dir(),
                                bytes: 42_000_000_000,
                            }];
                            app.goto(P::Games);
                            app.popup = if app.snapshot.as_deref() == Some("game-menu") {
                                D::Manage(i)
                            } else {
                                app.games[i].sources.push(model::Launch {
                                    target: Target::Epic("demo:cyberpunk".into()),
                                    dir: Default::default(),
                                    bytes: 0,
                                });
                                D::Sources(i)
                            };
                        }
                        Some("menu") => {
                            app.goto(P::Games);
                            app.studio.menu_at = (471., 258.);
                            app.studio.menu_more = true;
                            app.popup = D::Context(1);
                        }
                        Some("cyberpunk") => app.goto(P::Game(app.index("cyberpunk"))),
                        Some(
                            "dbd" | "witcher" | "cs2" | "cs2-dock" | "witcher-dock" | "deadlock"
                            | "wash" | "disks" | "localstats",
                        ) => {
                            let scene = app.snapshot.clone().unwrap();
                            let key = match scene.as_str() {
                                "disks" | "wash" => "cyberpunk",
                                "localstats" => "alan-wake",
                                _ => scene.trim_end_matches("-dock"),
                            };
                            let id = app.index(key);
                            if scene == "dbd" {
                                app.games[id].store = Store::Epic;
                                app.games[id].owned = false;
                            }
                            if scene == "localstats" {
                                let p = app
                                    .rt
                                    .prefs
                                    .played
                                    .entry(app.games[id].uid.clone())
                                    .or_default();
                                p.record(library::now() - 86400, 5840, true);
                                p.record(library::now(), 2392, true);
                            }
                            if scene == "deadlock" && app.rt.contacts.len() > 1 {
                                app.rt.contacts[1]
                                    .played
                                    .insert(format!("steam:{}", app.games[id].steam), 95);
                            }
                            app.goto(P::Game(id));
                            if scene == "wash" || scene.ends_with("-dock") {
                                app.scroll = 440.;
                                app.target = 440.;
                            }
                            if scene == "disks" {
                                app.popup = D::InstallDisk(id);
                            }
                        }
                        Some(
                            "epic-components"
                            | "compact-epic-components"
                            | "epic-components-loading"
                            | "epic-components-error"
                            | "epic-components-partial"
                            | "epic-components-lowspace"
                            | "epic-components-change"
                            | "epic-components-changed"
                            | "compact-epic-components-changed"
                            | "epic-components-properties"
                            | "compact-epic-components-properties",
                        ) => {
                            let i = app.preview_epic_install_game();
                            app.goto(P::Game(i));
                            let scene = app.snapshot.clone().unwrap();
                            if scene.ends_with("-properties")
                                || scene.ends_with("-changed")
                                || scene.ends_with("-change")
                            {
                                app.games[i].drive = 'D';
                                app.games[i].sources = vec![crate::model::Launch {
                                    target: crate::model::Target::Epic("ns:item:Fortnite".into()),
                                    dir: std::path::PathBuf::from(r"D:\DASH Games\Fortnite"),
                                    bytes: 47_186_990_270,
                                }];
                            }
                            if scene.ends_with("-properties") {
                                app.popup = D::Sources(i);
                            } else {
                                app.preview_components(i, scene.as_str());
                            }
                        }
                        Some("loading") => {
                            app.rt.boot.started = Some(Instant::now());
                            app.rt.boot.missing = 1;
                        }
                        Some("cart" | "compact-cart") => {
                            app.goto(P::Shop);
                            app.open_cart(cx);
                        }
                        Some("players" | "balances" | "owners") => {
                            let i = app.index("deadlock");
                            app.goto(P::Game(i));
                            app.popup = match app.snapshot.as_deref() {
                                Some("players") => D::Players,
                                Some("balances") => D::Balances,
                                _ => D::Owners(i),
                            };
                        }
                        Some(
                            "product-v2"
                            | "price-trends"
                            | "compact-price-trends"
                            | "epic-addons"
                            | "compact-epic-addons"
                            | "epic-editions"
                            | "compact-epic-editions"
                            | "compact-product"
                            | "store-check"
                            | "compact-store-check",
                        ) => app.preview_product(),
                        Some("accounts-screen" | "compact-accounts") => {
                            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
                            app.rt.steam.name = "Player".into();
                            app.rt.steam.games = Some(std::sync::Arc::new(Vec::new()));
                            app.goto(P::Settings);
                            app.studio.settings_tab = 0;
                        }
                        Some(
                            "settings"
                            | "options"
                            | "controls-prefs"
                            | "compact-controls-prefs"
                            | "in-game-prefs"
                            | "compact-in-game-prefs"
                            | "chat-prefs"
                            | "compact-chat-prefs"
                            | "library-prefs"
                            | "payment-prefs"
                            | "compact-library-prefs"
                            | "compact-payment-prefs"
                            | "compact-options"
                            | "queue-prefs"
                            | "compact-queue-prefs"
                            | "update-policy"
                            | "compact-update-policy"
                            | "schedule"
                            | "compact-schedule",
                        ) => {
                            app.goto(P::Settings);
                            app.studio.settings_tab =
                                match app.snapshot.as_deref().unwrap_or_default() {
                                    "options" | "compact-options" => 1,
                                    "controls-prefs" | "compact-controls-prefs" => {
                                        app.rt.prefs.controls.symbols =
                                            crate::controls::Symbols::PlayStation;
                                        5
                                    }
                                    "in-game-prefs" | "compact-in-game-prefs" => 6,
                                    "chat-prefs" | "compact-chat-prefs" => 7,
                                    "library-prefs" | "compact-library-prefs" => {
                                        app.rt.prefs.discovery_folders =
                                            vec![r"D:\Коллекция".into()];
                                        2
                                    }
                                    "payment-prefs" | "compact-payment-prefs" => 4,
                                    "queue-prefs" | "compact-queue-prefs" => 3,
                                    "update-policy" | "compact-update-policy" => {
                                        app.popup = D::UpdatePolicy;
                                        app.rt.prefs.game_updates =
                                            crate::install::UpdatePolicy::Favorites;
                                        3
                                    }
                                    "schedule" | "compact-schedule" => {
                                        app.rt.prefs.schedule.enabled = true;
                                        if app.snapshot.as_deref() == Some("compact-schedule") {
                                            app.target = 178.;
                                            app.scroll = 178.;
                                        } else {
                                            app.rt.prefs.install_drive = Some('D');
                                            app.rt.prefs.install_folders.insert(
                                                'D',
                                                std::path::PathBuf::from(r"D:\Игры\DASH"),
                                            );
                                        }
                                        3
                                    }
                                    _ => 0,
                                };
                        }
                        Some("credits") => {
                            app.goto(P::Settings);
                            app.target = 900.;
                            app.scroll = 900.;
                        }
                        Some("docs-shop") => {
                            app.rt.prefs.top_nav = false;
                            app.goto(P::Shop);
                        }
                        Some("flight-icon") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Games);
                            let width = f32::from(w.viewport_size().width);
                            let side = sidebar_width(width);
                            app.open_game(
                                app.index("alan-wake"),
                                [12. - side - page_padding(width - side), 51., 20., 20.],
                            );
                            app.studio.freeze = Some(0.33);
                        }
                        Some(name @ ("artwork" | "artwork-logo" | "artwork-grid" | "artwork-key" | "artwork-search" | "artwork-icon" | "compact-artwork")) => {
                            let name=name.to_owned();
                            app.sample_artwork(&name,cx);
                        }
                        Some(
                            "launch-options"
                            | "launch-variants"
                            | "compact-launch-options"
                            | "launch-epic"
                            | "compact-launch-epic"
                            | "launch-languages",
                        ) => {
                            let languages = app.snapshot.as_deref() == Some("launch-languages");
                            let epic = languages
                                || app
                                    .snapshot
                                    .as_deref()
                                    .is_some_and(|s| s.ends_with("-epic"));
                            let i = app.index(if epic { "alan-wake" } else { "deadlock" });
                            if epic {
                                app.games[i].store = Store::Epic;
                            }
                            app.rt.prefs.top_nav = true;
                            app.games[i].owned = true;
                            app.games[i].drive = 'D';
                            app.goto(P::Games);
                            app.goto(P::Game(i));
                            app.games[i].sources = vec![model::Launch {
                                target: if epic {
                                    Target::Epic("demo:alan-wake".into())
                                } else {
                                    Target::Steam(app.games[i].steam)
                                },
                                dir: std::path::PathBuf::from(r"D:\Games\Demo"),
                                bytes: 35_000_000_000,
                            }];
                            app.popup = D::Sources(i);
                            if let Some(scope) = app.play_scope(i, 0) {
                                app.edit_play(scope, install::play::Edit::Open, cx);
                                if let Some(draft) = app.play_draft.as_mut() {
                                    if epic {
                                        draft.mode = Some("ru".to_owned());
                                        draft.picker = languages;
                                        draft.editor.replace("-windowed -w 1920 -h 1080", 256);
                                    } else {
                                        draft.editor.replace("-novid +fps_max 120", 256);
                                        if app.snapshot.as_deref() == Some("launch-variants") {
                                            draft.choices = vec![
                                                (
                                                    "demo".into(),
                                                    "1. DirectX 11   ·   64 бит".into(),
                                                ),
                                                ("demo-vk".into(), "2. Vulkan   ·   64 бит".into()),
                                            ];
                                            draft.mode = Some("demo-vk".into());
                                            draft.picker = true;
                                        }
                                    }
                                }
                            }
                        }
                        Some(
                            "auto-game"
                            | "compact-auto-game"
                            | "game-language"
                            | "compact-game-language",
                        ) => {
                            let i = app.index("deadlock");
                            app.rt.prefs.top_nav = true;
                            app.rt.prefs.game_updates = crate::install::UpdatePolicy::All;
                            app.games[i].owned = true;
                            app.games[i].drive = 'D';
                            app.goto(P::Games);
                            app.goto(P::Game(i));
                            app.games[i].sources = vec![model::Launch {
                                target: Target::Steam(app.games[i].steam),
                                dir: std::path::PathBuf::from(r"D:\Games\Deadlock"),
                                bytes: 35_000_000_000,
                            }];
                            app.popup = D::Sources(i);
                            if matches!(
                                app.snapshot.as_deref(),
                                Some("game-language" | "compact-game-language")
                            ) {
                                if let Some(scope) = app.language_scope(i) {
                                    app.popup = D::Languages(scope);
                                }
                            }
                        }
                        Some("transfer-game" | "compact-transfer" | "transfer-wait") => {
                            let i = app.index("deadlock");
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Game(i));
                            let g = &app.games[i];
                            let mut t = library::downloads::Transfer::pending(
                                g.sources
                                    .first()
                                    .map(|s| s.target.clone())
                                    .unwrap_or(Target::Steam(g.steam)),
                                g.title.clone(),
                                None,
                            );
                            t.requested = None;
                            if app.snapshot.as_deref() == Some("transfer-wait") {
                                t.phase = library::downloads::Phase::Verifying;
                            } else {
                                t.phase = library::downloads::Phase::Downloading;
                                t.total = 585703200;
                                t.done = 260000000;
                                t.speed = 8_100_000;
                                t.logical_speed = Some(12_800_000);
                            }
                            app.rt.installs.preview_running(t.clone());
                            app.rt.transfers.push(t);
                        }
                        Some(
                            "flight-home" | "flight-library" | "flight-return" | "flight-store",
                        ) => {
                            let mode = app.snapshot.clone().unwrap();
                            app.rt.prefs.top_nav = true;
                            let width = f32::from(w.viewport_size().width);
                            let height = f32::from(w.viewport_size().height) - view::TOP_NAV;
                            let pad = page_padding(width);
                            let full = width - pad * 2.;
                            let (game, origin) = if mode == "flight-home" {
                                (app.current(), view::home::hero_bounds(full, height, 0.))
                            } else if mode == "flight-store" {
                                app.goto(P::Shop);
                                (
                                    app.spotlight().unwrap_or(0),
                                    [
                                        -store_padding(width),
                                        0.,
                                        width,
                                        (width * 0.317)
                                            .clamp(330., (height * 0.465).clamp(351., 540.)),
                                    ],
                                )
                            } else {
                                app.goto(P::Games);
                                let area = width - sidebar_width(width);
                                let inner = area - 2. * page_padding(area);
                                let gap = (inner * 0.012).clamp(14., 21.).floor();
                                let cw =
                                    (inner + gap) / (inner / 175.).floor().clamp(4., 10.) - gap;
                                (app.index("cyberpunk"), [0., 247., cw, (cw * 1.5).round()])
                            };
                            app.open_game(game, origin);
                            if mode == "flight-return" {
                                app.studio.progress = 1.;
                                app.go_back();
                            }
                            app.studio.freeze =
                                Some(if mode == "flight-home" { 0.31 } else { 0.42 });
                        }
                        Some("patches") => {
                            app.goto(P::Games);
                            for g in app
                                .games
                                .iter()
                                .filter(|g| g.owned && g.installed())
                                .take(3)
                            {
                                let mut t = library::downloads::Transfer::pending(
                                    g.sources
                                        .first()
                                        .map(|s| s.target.clone())
                                        .unwrap_or(Target::Steam(g.steam)),
                                    g.title.clone(),
                                    None,
                                );
                                t.phase = library::downloads::Phase::Update;
                                app.rt.transfers.push(t);
                            }
                        }
                        Some(
                            "glass" | "glass-game" | "glass-dock" | "library-news" | "docs-library"
                            | "friends-shelf" | "home-gift" | "home-news" | "compact-home-news",
                        ) => {
                            let mode = app.snapshot.clone().unwrap();
                            app.rt.prefs.top_nav = true;
                            app.rt.name = "дич".into();
                            if mode == "docs-library" {
                                app.rt.name = "Player".into();
                            }
                            if mode.ends_with("-news") || mode == "docs-library" {
                                if mode.ends_with("home-news") {
                                    app.goto(P::Home);
                                    app.scroll = std::env::var("DASH_PREVIEW_SCROLL")
                                        .ok()
                                        .and_then(|v| v.parse().ok())
                                        .unwrap_or(size_h - 76.);
                                    app.target = app.scroll;
                                } else {
                                    app.goto(P::Games);
                                }
                                for g in app.games.iter().filter(|g| g.owned) {
                                    if let Some(&(title, date, _)) = steam_data::news(g.key).first()
                                    {
                                        app.rt.feed.insert(
                                            g.uid.clone(),
                                            library::network::Story {
                                                featured: None,
                                                timestamp: 0,
                                                title: title.into(),
                                                date: date.into(),
                                                link: String::new(),
                                                image: None,
                                            },
                                        );
                                    }
                                }
                            } else if mode == "home-gift" {
                                let (epic, _) = library::network::free_games(app.region);
                                app.rt.shop = Some(library::network::Storefront {
                                    epic,
                                    complete: true,
                                    ..Default::default()
                                });
                                app.scroll = 600.;
                                app.target = 600.;
                            } else if mode == "friends-shelf" {
                                for (n, f) in app.rt.contacts.iter_mut().enumerate() {
                                    let key = format!("steam:{}", [730, 1422450, 252490][n % 3]);
                                    f.last_played.insert(
                                        key.clone(),
                                        library::now().saturating_sub((1 + n as u64 % 5) * 86400),
                                    );
                                    f.played.insert(key, 60);
                                }
                                app.scroll = 1550.;
                                app.target = 1550.;
                            } else if mode != "glass" {
                                app.goto(P::Game(app.index("deadlock")));
                                if mode == "glass-dock" {
                                    app.scroll = 560.;
                                    app.target = 560.;
                                }
                            }
                        }
                        Some("upper" | "compact-upper" | "upper-account") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Games);
                            if app.snapshot.as_deref() == Some("upper-account") {
                                app.popup = D::Account;
                            }
                        }
                        Some("filters") => {
                            app.goto(P::Games);
                            app.popup = D::Filters;
                        }
                        Some("gtav" | "fortnite" | "home-epic") => {
                            let gta = app.snapshot.as_deref() == Some("gtav");
                            let report = library::Sources::detect().scan();
                            if let Some(mut g) = report.games.into_iter().find(|g| {
                                if gta {
                                    g.steam == 3240220
                                } else {
                                    g.title == "Fortnite"
                                }
                            }) {
                                g.time = 0;
                                g.last.clear();
                                g.trophies = None;
                                if app.snapshot.as_deref() == Some("home-epic") {
                                    g.stamp = 0;
                                    g.time = 36;
                                    g.last = "36 мин назад".into();
                                    app.games.insert(1, g);
                                } else {
                                    app.games.push(g);
                                    app.demo = false;
                                    app.rt.drives = report.drives;
                                    app.goto(P::Game(app.games.len() - 1));
                                }
                            }
                        }
                        Some("filegame") => {
                            app.demo = false;
                            app.popup = D::Add;
                            app.input.clear();
                        }
                        Some("related") => {
                            app.goto(P::Game(app.index("deadlock")));
                            app.scroll = 1100.;
                            app.target = 1100.;
                        }
                        Some("overlay-downloads") => app.preview_downloads(false),
                        Some("overlay-notes") => {
                            app.rt.prefs.overlay_notes.insert(
                                app.games[0].uid.clone(),
                                vec![
                                    "Встретиться у северного выхода. Запасной путь через тоннель."
                                        .into(),
                                    "В следующую вылазку взять аптечки и дымовые гранаты.".into(),
                                ],
                            );
                        }
                        Some(
                            scene @ ("tracking-external"
                            | "compact-tracking-external"
                            | "tracking-mixed"
                            | "tracking-idle"
                            | "tracking-history"
                            | "compact-tracking-history"
                            | "tracking-schedule"
                            | "compact-tracking-side"
                            | "tracking-paused"
                            | "tracking-stalled"),
                        ) => {
                            let scene = scene.to_string();
                            app.preview_transfer_scene(&scene);
                            app.rt.prefs.network_bits = scene == "tracking-mixed";
                            app.goto(P::Downloads);
                        }
                        Some("tracking" | "compact-tracking" | "tracking-verify") => {
                            app.preview_downloads(
                                app.snapshot.as_deref() == Some("tracking-verify"),
                            );
                            app.goto(P::Downloads);
                        }
                        Some("downloads") => {
                            app.rt.transfers =
                                library::downloads::snapshot(&library::Sources::detect());
                            let report = library::scan_for_preview();
                            for game in report.games.into_iter().filter(|g| {
                                app.rt
                                    .transfers
                                    .iter()
                                    .any(|t| t.target == Target::Steam(g.steam))
                            }) {
                                app.games.push(game);
                            }
                            app.goto(P::Downloads);
                        }
                        Some("mixed-wishes" | "compact-mixed-wishes") => {
                            match std::env::var("DASH_PREVIEW_WISH").as_deref() {
                                Ok("product") => {
                                    app.preview_dual_wish(cx);
                                }
                                Ok("epic") => {
                                    app.preview_dual_wish(cx);
                                    app.rt.prefs.wishlist.clear();
                                }
                                _ => app.preview_mixed_wishes(cx),
                            }
                        }
                        Some("wishlist") => {
                            app.rt.prefs.wishlist = app
                                .games
                                .iter()
                                .filter(|g| g.key != "custom")
                                .take(8)
                                .map(|g| crate::wishlist::Saved {
                                    title: g.title.clone(),
                                    steam: g.steam,
                                    slug: g.epic_slug.clone(),
                                    epic: g.store == Store::Epic,
                                })
                                .collect();
                            app.goto(P::Wishlist);
                        }
                        Some(
                            "wardrobe"
                            | "compact-wardrobe"
                            | "wardrobe-remove"
                            | "compact-wardrobe-remove"
                            | "mini-profile"
                            | "compact-mini-profile",
                        ) => {
                            app.goto(P::Showcase);
                            app.wardrobe_preview();
                        }
                        Some("friend-profile" | "friend-private" | "compact-friend-profile") => {
                            app.profile_preview();
                            app.goto(P::Showcase);
                            app.friend_profile_preview();
                        }
                        Some("profile-epic" | "compact-profile-epic") => {
                            app.profile_preview();
                            app.preview_epic_awards(cx);
                            app.preview_epic_titles();
                            app.goto(P::Showcase);
                            app.goto(P::EpicProfile);
                        }
                        Some(
                            "profile-steam"
                            | "compact-profile-steam"
                            | "profile-badges"
                            | "compact-profile-badges"
                            | "profile-games"
                            | "compact-profile-games"
                            | "profile-activity"
                            | "compact-profile-activity"
                            | "profile-reviews"
                            | "compact-profile-reviews"
                            | "profile-guides"
                            | "compact-profile-guides"
                            | "profile-guide"
                            | "compact-profile-guide"
                            | "profile-photos"
                            | "compact-profile-photos"
                            | "profile-photo"
                            | "compact-profile-photo"
                            | "profile-mini",
                        ) => {
                            app.profile_preview();
                            app.goto(P::Showcase);
                            app.goto(P::SteamProfile);
                            app.preview_comments();
                            app.preview_profile_shelf();
                            if matches!(
                                app.snapshot.as_deref(),
                                Some(
                                    "profile-photos"
                                        | "compact-profile-photos"
                                        | "profile-photo"
                                        | "compact-profile-photo"
                                )
                            ) {
                                app.preview_profile_gallery();
                            }
                            if app.snapshot.as_deref() == Some("profile-mini") {
                                app.popup = D::SteamMini;
                            }
                        }
                        Some("profile-edit" | "compact-profile-edit") => {
                            app.profile_preview();
                            app.goto(P::Showcase);
                            app.rt.prefs.top_nav = true;
                            use crate::profile::editor::Tab;
                            let tab =
                                match std::env::var("DASH_PREVIEW_EDIT").as_deref().unwrap_or("") {
                                    "avatar" => Tab::Avatar,
                                    "theme" => Tab::Theme,
                                    "location" => Tab::Location,
                                    "modifier" => Tab::Modifier,
                                    "group" => Tab::Group,
                                    "exhibits" | "info" => Tab::Exhibits,
                                    "badge" => Tab::Badge,
                                    "privacy" => Tab::Privacy,
                                    _ => Tab::General,
                                };
                            app.begin_steam_editor(false, tab, cx);
                        }
                        Some("showcase" | "compact-showcase") => {
                            app.profile_preview();
                            app.goto(P::Showcase);
                        }
                        Some("lookup" | "dual") => {
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            app.store_query = if app.snapshot.as_deref() == Some("lookup") {
                                "Alan Wake 2"
                            } else {
                                "Cyberpunk 2077"
                            }
                            .into();
                            app.lookup(cx);
                        }
                        Some(
                            "deals" | "compact-store" | "compact-offers" | "epicdeals" | "campaign"
                            | "scrolltest" | "storelive" | "chart-mid" | "chart-edge"
                            | "offers-mid" | "offers2" | "football" | "offers" | "personal"
                            | "tops" | "categories",
                        ) => {
                            if app.snapshot.as_deref() == Some("tops") {
                                app.studio.market_tab = 1;
                            }
                            let deals = app.snapshot.as_deref() == Some("offers");
                            let epic = app.snapshot.as_deref() == Some("epicdeals");
                            let campaign = epic || app.snapshot.as_deref() == Some("campaign");
                            app.demo = false;
                            app.goto(P::Shop);
                            app.update_page(cx);
                            if campaign {
                                app.goto(P::Sale(if epic { Store::Epic } else { Store::Steam }));
                            }
                            app.scroll = if deals {
                                1375.
                            } else if campaign || app.snapshot.as_deref() == Some("deals") {
                                0.
                            } else {
                                910.
                            };
                            app.target = app.scroll;
                        }
                        Some("chart") => {
                            app.goto(P::Shop);
                            app.scroll = 990.;
                            app.target = 990.;
                        }
                        Some("store2") => {
                            app.goto(P::Shop);
                            app.scroll = 1140.;
                            app.target = 1140.;
                        }
                        Some("store3") => {
                            app.goto(P::Shop);
                            app.scroll = 1700.;
                            app.target = 1700.;
                        }
                        Some("discover") => app.goto(P::Shop),
                        Some("shelves") => {
                            app.goto(P::Games);
                            app.studio.rearrange = false;
                        }
                        Some("kcd") => app.goto(P::Game(6)),
                        Some("sticky") => {
                            app.goto(P::Game(0));
                            app.scroll = 510.;
                            app.target = 510.;
                        }
                        Some("recommend") => {
                            app.scroll = 700.;
                            app.target = 700.;
                        }
                        Some("morph") => {
                            app.open_game(1, [50., 628., 169., 254.]);
                            app.studio.freeze = Some(0.39);
                        }

                        Some("game") => app.goto(P::Game(0)),
                        Some("local") => app.goto(P::Game(5)),
                        Some("shop" | "marks" | "compact-marks") => app.goto(P::Shop),
                        Some("storage" | "compact-storage") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Settings);
                            app.goto(P::Storage);
                        }
                        Some("friends") => app.goto(P::Friends),
                        Some("friends-playing" | "compact-friends-playing") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Friends);
                            if std::env::var("DASH_PREVIEW_STARS").as_deref() != Ok("1")
                                && std::env::var("DASH_PREVIEW_PARTY").as_deref() != Ok("all")
                            {
                                app.preview_friends_playing();
                            }
                        }
                        Some("friends-find") => {
                            app.rt.prefs.top_nav = true;
                            app.goto(P::Friends);
                            app.preview_friend_search("Epic");
                        }
                        Some("stats") => app.goto(P::Stats),
                        Some(
                            "folder-editor"
                            | "compact-folder-editor"
                            | "folder-list"
                            | "compact-list",
                        ) => {
                            app.goto(P::Games);
                            app.list = true;
                            for s in &mut app.studio.shelves {
                                s.folded = s.special != 0 || s.name != "Кооператив";
                                s.expansion = if s.folded { 0. } else { 1. };
                            }
                            if matches!(
                                app.snapshot.as_deref(),
                                Some("folder-editor" | "compact-folder-editor")
                            ) {
                                app.popup = D::FolderContents(2);
                            }
                        }
                        Some("list") => {
                            app.goto(P::Games);
                            app.list = true
                        }
                        Some("blur") => {
                            app.goto(P::Game(0));
                            app.scroll = 195.;
                            app.target = 195.;
                            app.tint = true;
                        }
                        Some("add") => {
                            app.act(A::Show(D::Add), cx);
                            app.input = "Alan-Wake-II".into()
                        }
                        _ => {}
                    }
                    #[cfg(feature = "previews")]
                    if std::env::var("DASH_PREVIEW_QUIET").as_deref() == Ok("1") {
                        app.preview_muted_chats();
                    }
                    #[cfg(feature = "previews")]
                    if std::env::var("DASH_PREVIEW_FRIEND_MENU").as_deref() == Ok("1")
                        && app.rt.couch.active
                        && app.rt.couch.tab == crate::couch::Tab::Friends
                    {
                        app.couch_input(crate::gamepad::Button::X, cx);
                    }
                    let _ = (&mut app, cx);
                    app
                })
            })
            .detach_and_log_err(cx);
            if !cfg!(feature = "previews") {
                cx.activate(true);
            }
        });
    Ok(())
}

#[cfg(all(test, feature = "previews"))]
mod interaction_tests;

fn restore_window(cx: &App) -> Option<WindowBounds> {
    if cfg!(feature = "previews") {
        return None;
    }
    let ([x, y, w, h], max): ([f32; 4], bool) =
        serde_json::from_slice(&std::fs::read(library::data_path().join("window.json")).ok()?)
            .ok()?;
    let screen = cx
        .displays()
        .into_iter()
        .map(|d| d.visible_bounds())
        .max_by_key(|r| {
            let dx = f32::from(r.origin.x);
            let dy = f32::from(r.origin.y);
            (((dx + f32::from(r.size.width)).min(x + w) - dx.max(x)).max(0.)
                * ((dy + f32::from(r.size.height)).min(y + h) - dy.max(y)).max(0.))
                as i64
        })?;
    let (a, b, sw, sh) = (
        f32::from(screen.origin.x),
        f32::from(screen.origin.y),
        f32::from(screen.size.width),
        f32::from(screen.size.height),
    );
    let (w, h) = (w.max(920.).min(sw), h.max(600.).min(sh));
    let rect = Bounds::new(
        point(px(x.max(a).min(a + sw - w)), px(y.max(b).min(b + sh - h))),
        size(px(w), px(h)),
    );
    Some(if max {
        WindowBounds::Maximized(rect)
    } else {
        WindowBounds::Windowed(rect)
    })
}
