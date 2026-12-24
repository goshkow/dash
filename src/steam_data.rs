// Local snapshots of the public Steam Community achievement pages and ISteamNews.
pub fn app_id(key: &str) -> u32 {
    match key {
        "arc" => 1808500,
        "alan-wake" => 108710,
        "cyberpunk" => 1091500,
        "rdr2" => 1174180,
        "deadlock" => 1422450,
        "cs2" => 730,
        "kcd" => 1771300,
        "elden-ring" => 1245620,
        "witcher" => 292030,
        "apex" => 1172470,
        "gta" => 271590,
        "finals" => 2073850,
        "outlast" => 1304930,
        "rust" => 252490,
        "forest" => 1326470,
        "overwatch" => 2357570,
        "dying-light" => 534380,
        "mafia" => 1030840,
        "hogwarts" => 990080,
        "hades" => 1145360,
        "hollow-knight" => 367520,
        "dbd" => 381210,
        "tsushima" => 2215430,
        _ => 0,
    }
}
pub fn achievements(key: &str) -> &'static [&'static str] {
    match key {
        "arc" => &[
            "Scavenger",
            "Well-Traveled",
            "The Big Haul",
            "Three Birds, One Stone",
            "Snitches get Stitches",
            "Escape Artist",
            "Rite of Passage",
            "Into Thin Air",
        ],
        "alan-wake" => &[
            "Follow the Light",
            "Nordic Walking",
            "Bright Falls' Finest",
            "Boob Tube",
            "Under a Thin Layer of Skin",
            "Park Ranger",
            "Heavy Metal",
            "Iron Horse",
        ],
        "cyberpunk" => &[
            "The Fool",
            "The Devil",
            "It's Elementary",
            "I Am The Law",
            "Greetings from Pacifica!",
            "The Wasteland",
            "Little Tokyo",
            "Mean Streets",
        ],
        "rdr2" => &[
            "Back in the Mud",
            "Best in the West",
            "Gold Rush",
            "Friends With Benefits",
            "Hobby Horse",
            "Breaking and Entering",
            "Artificial Intelligence",
            "Take From the Rich",
        ],
        "kcd" => &[
            "Déjà Vu",
            "Silence is Golden",
            "Overkill",
            "Lights Out",
            "Hic-Hic-Boom",
            "Henry the Bruiser",
            "Die Another Day",
            "True Cardinal",
        ],
        "elden-ring" => &[
            "Elden Ring",
            "Elden Lord",
            "Legendary Armaments",
            "Legendary Ashen Remains",
            "Legendary Sorceries and Incantations",
            "Legendary Talismans",
        ],
        "witcher" => &[
            "Lilac and Gooseberries",
            "Ran the Gauntlet",
            "Walked the Path",
            "Geralt: The Professional",
            "The Enemy of My Enemy",
            "Humpty Dumpty",
            "Environmentally Unfriendly",
            "Kaer Morhen Trained",
        ],
        "apex" => &[
            "The Player",
            "Decked Out",
            "Team Player",
            "Fully Kitted",
            "Jumpmaster",
            "Well-Rounded",
            "Kill Leader",
            "Apex Assault",
        ],
        "gta" => &[
            "Welcome to Los Santos",
            "Career Criminal",
            "San Andreas Sightseer",
            "All's Fare in Love and War",
            "TP Industries Arms Race",
            "Multi-Disciplined",
            "From Beyond the Stars",
            "A Mystery, Solved",
        ],
        "finals" => &[
            "Participation Ribbon",
            "Initial Deposit",
            "Med Student",
            "Returning Contestant",
            "Green Light",
            "Mass Medium",
            "Play The Heavy",
            "Rising Star",
        ],
        "rust" => &[
            "Place Camp Fire",
            "Craft Camp Fire",
            "Collect Wood",
            "Craft Stone Hatchet",
            "Collect 200 Stone",
            "Craft Stone Pickaxe",
            "Place Sleeping Bag",
            "Collect 700 Wood",
        ],
        "forest" => &["THIS CAN’T BE HEALTHY", "BLOCKBUSTER", "GUMSHOE"],
        "overwatch" => &[
            "Die Die Die... Die",
            "Centenary",
            "Level 10",
            "Level 25",
            "Level 50",
            "Slice and Dice",
            "Undying",
            "The Path Is Closed",
        ],
        "dying-light" => &[
            "Into the Unknown",
            "First Shot",
            "Herzlich Wilkommen!",
            "Under Pressure",
            "On the Trail of the Enemy",
            "Get Outta My House!",
            "Municipal Services",
            "Tunnel Entrance",
        ],
        "mafia" => &[
            "A Chase through the Night",
            "The Back Streets of Little Italy",
            "The Way this City Works",
            "Gangs of Lost Heaven",
            "Neighborhood Hero",
            "Good Night for a Walk Anyways",
            "Storm Cloud over Chinatown",
            "Murder in the House of God",
        ],
        "hogwarts" => &[
            "The Sort Who Makes an Entrance",
            "Challenge Accepted",
            "Collector's Edition",
            "A Keen Sense of Spell",
            "The Root of the Problem",
            "The Nature of the Beast",
            "Going Through the Potions",
            "Put Down Roots",
        ],
        "hades" => &[
            "Escaped Tartarus",
            "Escaped Asphodel",
            "Escaped Elysium",
            "Champion of Elysium",
            "Hold the Onions",
            "Is There No Escape?",
            "Weapon of Fate",
            "To Charon's Credit",
        ],
        "hollow-knight" => &[
            "Charmed",
            "Enchanted",
            "Blessed",
            "Protected",
            "Masked",
            "Soulful",
            "Worldsoul",
            "Falsehood",
        ],
        "dbd" => &[
            "The Grand Sacrifice",
            "A bite for the Entity",
            "A feast for the Entity",
            "Blood on your hands",
            "Jump Scares",
            "The Grind",
            "Escape Artist",
            "Made it out alive!",
        ],
        "tsushima" => &[
            "Living Legend",
            "Gathering Storm",
            "Helping Sword Hand",
            "Flash of Steel",
            "Witness Protection",
            "Open for Business",
            "There Can Be Only One",
            "Have a Nice Fall",
        ],
        _ => &[],
    }
}
pub fn news(key: &str) -> &'static [(&'static str, &'static str, u64)] {
    match key {
        "forest" => &[
            (
                "Unity security update",
                "3 октября 2025",
                543369627969783388,
            ),
            ("Hotfix", "21 января 2025", 587257174530458384),
            ("Hotfix", "20 января 2025", 587257174530458333),
        ],
        "deadlock" => &[
            (
                "Делец возвращается на праздники...",
                "22 декабря 2026",
                675140507765047883,
            ),
            (
                "Режим «Уличная стычка»: исправления от 19.12.2026",
                "20 декабря 2026",
                448834719639929802,
            ),
            (
                "Праздничные поздравления из Нью-Йорка",
                "10 декабря 2026",
                708916870625886389,
            ),
        ],
        "outlast" => &[
            (
                " Hotfix Patch Notes | Project Cerberus - Dec. 22",
                "22 декабря 2026",
                476982216526661448,
            ),
            (
                " Hotfix Patch Notes | Project Cerberus - Dec. 18",
                "18 декабря 2026",
                690903106461893169,
            ),
            (
                "Project Cerberus Patch Notes | Season 8: New Prime Asset, New Trial, & more",
                "8 декабря 2026",
                683020539207355663,
            ),
        ],
        "dbd" => &[
            (
                "Art Wishes You a Very Bloody Holiday!",
                "22 декабря 2026",
                392539724814746221,
            ),
            (
                "Live Balance Update | December 17, 2026",
                "17 декабря 2026",
                716798261583677551,
            ),
            (
                "Live Balance Update | December 10, 2026",
                "10 декабря 2026",
                716798261583675971,
            ),
        ],
        "gta" => &[
            (
                "Наслаждайтесь праздниками в GTA Online за рулем бесплатного Maibatsu MonstroCiti",
                "4 декабря 2026",
                685272339021038545,
            ),
            (
                "Завершите ограбление центра Kortz и проверните множество других налетов",
                "6 ноября 2026",
                685269908095762602,
            ),
            (
                "Весь октябрь вас ждет жуткое веселье по случаю Хэллоуина в GTA Online",
                "5 октября 2026",
                710036425059338226,
            ),
        ],
        "kcd" => &[
            (
                "Kingdom Come: Deliverance II - up to -70% during the Steam Winter Sale!",
                "18 декабря 2026",
                649244263790413475,
            ),
            (
                "Kingdom Come: Deliverance II X The Blood of the Dawnwalker",
                "17 декабря 2026",
                649244263790413770,
            ),
            (
                "Couch Steam: Kingdom Come: Deliverance meets The Blood of Dawnwalker",
                "15 декабря 2026",
                649244263790413494,
            ),
        ],
        "cyberpunk" => &[
            (
                "Добро пожаловать в Cyberpunk: Night City Stories",
                "11 декабря 2026",
                706665159038337578,
            ),
            (
                "Вышел патч 2.51 для Cyberpunk 2077",
                "8 декабря 2026",
                671761540138929447,
            ),
            (
                "Вы в центре внимания! - Cyberpunk: Edgerunners 2: Новая легенда Найт-Сити",
                "27 ноября 2026",
                671760905424339015,
            ),
        ],
        "dying-light" => &[
            (
                "35 Years of Techland: It All Started With a Love for Games - Part 2",
                "22 декабря 2026",
                240543238432229372,
            ),
            (
                "Community Survey: Techland!",
                "22 декабря 2026",
                240543238432229234,
            ),
            (
                "Save Up to 90% on Dying Light 2 Stay Human",
                "18 декабря 2026",
                240543238432227749,
            ),
        ],
        "witcher" => &[
            (
                "Vote for The Witcher 3: Wild Hunt in this year's Steam Awards!",
                "20 декабря 2026",
                448834719639929615,
            ),
            (
                "Ведьмак 4 - Мир на грани | Кинематографический трейлер с The Game Awards 2026",
                "11 декабря 2026",
                737064457493021251,
            ),
            (
                "Патч 5.02 для Обновлённого издания «Ведьмак 3: Дикая охота» уже доступен",
                "26 ноября 2026",
                680768104678031438,
            ),
        ],
        "elden-ring" => &[
            (
                "Vote for ELDEN RING in the Steam Awards 2026!",
                "22 декабря 2026",
                553543412010190804,
            ),
            (
                "Alexander, Warrior Jar Artisan Keycap has arrived!",
                "30 октября 2026",
                690898029101717899,
            ),
            (
                "STARSCOURGE RADAHN JOINS THE ELDEN RING FIGUARTS MINI SERIES",
                "5 октября 2026",
                681888927386173643,
            ),
        ],
        "hollow-knight" => &[
            (
                "Patch Version 1.5.12620 Now Live",
                "27 марта 2026",
                529875497931243580,
            ),
            (
                "Patch Version 1.5.12459 Now Live",
                "5 февраля 2026",
                526493182068785899,
            ),
            (
                "Cross-platform Cloud Saves",
                "11 августа 2022",
                3406429723545099871,
            ),
        ],
        "finals" => &[
            ("Update 12.8.0", "17 декабря 2026", 204514440888975476),
            ("Hotfix 12.7.1", "16 декабря 2026", 684147707010351330),
            (
                "Jingle Blast is live with update 12.7.0!",
                "10 декабря 2026",
                704413270998515760,
            ),
        ],
        "rust" => &[
            (
                "ROAM ALONe - Rustmas 2026",
                "17 декабря 2026",
                762960796751757701,
            ),
            ("SKIN DEEP", "3 декабря 2026", 672887440046817635),
            ("PRINTED AND POLISHED", "5 ноября 2026", 672884902358680240),
        ],
        "hades" => &[
            (
                "See the Hades Art Exhibition!",
                "15 декабря 2026",
                706665159038339039,
            ),
            (
                "New Hades Merchandise!",
                "24 ноября 2026",
                671760271681783064,
            ),
            (
                "Watch the Hades Orchestral Concert, Live from London!",
                "16 июня 2026",
                693137779588073398,
            ),
        ],
        "alan-wake" => &[
            ("Update Notes", "10 сентября 2024", 4617966511043605561),
            (
                "Alan Wake Sunset Sale -90% from May 13th to 15th",
                "12 мая 2017",
                2914348127393062553,
            ),
            (
                "Alan Wake's American Nightmare is now released!",
                "22 мая 2012",
                2914348127393063569,
            ),
        ],
        "hogwarts" => &[
            (
                "Скидки на зимних распродажах WB Games!",
                "17 декабря 2026",
                692029006368735810,
            ),
            (
                "Патч для игры «Хогвартс. Наследие» на ПК - 1 декабря 2026 года",
                "1 декабря 2026",
                675138605143819380,
            ),
            (
                "WB Games отмечает сбережения в Черную пятницу!",
                "23 ноября 2026",
                675137971401261705,
            ),
        ],
        "mafia" => &[
            (
                "Mafia Family Business #7 - Looking Back on 2026",
                "18 декабря 2026",
                373399425881473559,
            ),
            (
                "Зимние скидки на лучшие игры 2K.",
                "17 декабря 2026",
                698784405808742529,
            ),
            (
                "Mafia Family Business #6 - Celebrating Mafia III's 10-year anniversary",
                "9 октября 2026",
                694274460775088771,
            ),
        ],
        "tsushima" => &[
            (
                "2026 PlayStation Winter Sale",
                "17 декабря 2026",
                395917426120720483,
            ),
            (
                "Ghost of Tsushima Director's Cut Patch 9 Release Notes",
                "3 декабря 2026",
                669509105613802475,
            ),
            (
                "Improved DualSense Edge support for Ghost of Tsushima DIRECTOR'S CUT",
                "8 июля 2026",
                676250550367425839,
            ),
        ],
        "overwatch" => &[
            (
                " Shot in the Dark | Hudson Hero Trailer",
                "8 декабря 2026",
                678516304865397861,
            ),
            (
                "Welcome to Winter Wanderland",
                "8 декабря 2026",
                678516281836568619,
            ),
            (
                "Overwatch Reign of Talon - Season 6: Chasing Shadows Now Live",
                "8 декабря 2026",
                678516939583130275,
            ),
        ],
        "cs2" => &[
            (
                "FURIA - чемпионы сингапурского мейджора",
                "16 декабря 2026",
                687524885344290673,
            ),
            (
                "Обновление Counter-Strike 2",
                "16 декабря 2026",
                697658505892463122,
            ),
            (
                "Гранд-финал сингапурского мейджора",
                "12 декабря 2026",
                687524885344290194,
            ),
        ],
        "arc" => &[
            ("Store Update 2.11.0", "22 декабря 2026", 677391786182705228),
            ("Store Update 2.10.0", "15 декабря 2026", 677391786182705226),
            ("Live Update 2.9.0", "8 декабря 2026", 719049336226319887),
        ],
        "apex" => &[
            (
                "Apex Legends™ End of Year Sale",
                "23 декабря 2026",
                448834719639930894,
            ),
            (
                "Anti-Cheat Enforcement Update - 12/16/2026",
                "16 декабря 2026",
                675140507765047876,
            ),
            (
                "Apex Legends: Latest Update 12/15/2026",
                "16 декабря 2026",
                675140507765047307,
            ),
        ],
        "rdr2" => &[
            (
                "Большие бонусы для всех ролей в Red Dead Online",
                "2 июня 2026",
                679625712454339434,
            ),
            (
                "Станьте натуралистом и охраняйте дикую природу фронтира в Red Dead Online",
                "5 мая 2026",
                705518873931155582,
            ),
            (
                "Сорвите куш за задания по продаже товара в Red Dead Online",
                "31 марта 2026",
                524245998393885870,
            ),
        ],
        _ => &[],
    }
}

pub fn summary(key: &str, n: usize) -> Option<&'static str> {
    Some(match (key, n) {
        ("arc", 0) => {
            "В магазине появилась борода «Якорь». Обновление доступно без перезапуска игры."
        }
        ("arc", 1) => "Вышел набор Remnant Stencil. Разработчики также изменили подбор соперников.",
        ("arc", 2) => {
            "Вторая часть Flickering Flames принесла два новых условия на картах и новые награды."
        }
        ("kcd", 0) => {
            "Зимняя распродажа в Steam. Скидка на продолжение приключений Индржиха доходит до 70%."
        }
        ("kcd", 1) => {
            "Два средневековых мира в одном комплекте. Отправляйтесь из Богемии в долину Сангоры."
        }
        ("kcd", 2) => {
            "Warhorse и Rebel Wolves встретились на совместной трансляции о двух ролевых играх."
        }
        _ => return None,
    })
}
