//! Rodent profile metadata and session-only personality selection state.

use eframe::egui::Image;

use crate::engine::{OptionDecl, OptionType};
use crate::design;

/// One Rodent personality in the personality-sheet display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonalityProfile {
    /// Exact UCI combo value and Rodent README heading.
    pub name: &'static str,
    /// Exact description from the Rodent README.
    pub description: &'static str,
    /// Registered embedded SVG path for this profile.
    pub icon_uri: &'static str,
}

impl PersonalityProfile {
    /// Resolve this profile's registered image.
    pub fn icon(self) -> Option<Image<'static>> {
        design::personality_icon(self.name)
    }
}

/// Profile names follow Rodent `personalities/basic.ini` in authored 4×4
/// sheet order; the runtime UCI combo gates which entries are selectable.
pub const PERSONALITY_PROFILES: [PersonalityProfile; 16] = [
    PersonalityProfile {
        name: "Amanda",
        description: "First and foremost, an attacker; her second consideration is piece activity. Plays gambit openings.",
        icon_uri: "bytes://personality_amanda.svg",
    },
    PersonalityProfile {
        name: "Ampere",
        description: "A sharp, hyper-aggressive attacking style designed to play energetic, high-voltage chess.",
        icon_uri: "bytes://personality_ampere.svg",
    },
    PersonalityProfile {
        name: "Cloe",
        description: "Cloe likes closed positions, pawn storms and sound pawn structure. The only thing she prefers to a closed position is a closed position with a single open file, owned by her rooks. She is a proud practitioner of the French and King’s Indian defenses.",
        icon_uri: "bytes://personality_cloe.svg",
    },
    PersonalityProfile {
        name: "Deborah",
        description: "Picture her as a dark-haired, slender, melancholy woman. She is a defensive player who likes bishops.",
        icon_uri: "bytes://personality_deborah.svg",
    },
    PersonalityProfile {
        name: "Defender",
        description: "Imagine him in an expensive suit, looking more like a CEO than a chess player. Strong, rational, if mildly pessimistic personality. Plays solid openings. Ready to take draw in dead equal positions.",
        icon_uri: "bytes://personality_defender.svg",
    },
    PersonalityProfile {
        name: "Dynamic",
        description: "A Grandmaster-strength style built around piece mobility, open lines, and active, flexible play.",
        icon_uri: "bytes://personality_dynamic.svg",
    },
    PersonalityProfile {
        name: "Grumpy",
        description: "Imagine him as a player already past his prime, disrespectful towards his opponents and still quite dangerous. Grumpy likes restricting enemy movement and attacking, enjoys closed positions and expects to win. Because of his age, he plays mostly not too modern openings (for example, he likes Tarrasch defense).",
        icon_uri: "bytes://personality_grumpy.svg",
    },
    PersonalityProfile {
        name: "Partisan",
        description: "He starts slowly, using openings that do not occupy much space in the center, but don’t be lulled in a false sense of security. Later he goes for a vicious attacks.",
        icon_uri: "bytes://personality_partisan.svg",
    },
    PersonalityProfile {
        name: "Pawnsacker",
        description: "Picture him as a young, up-and-coming grandmaster, who has not yet reached his true potential. Thin, energetic, likes flashy moves a bit too much. He tends to part with his pawns from time to time.",
        icon_uri: "bytes://personality_pawnsacker.svg",
    },
    PersonalityProfile {
        name: "Balanced",
        description: "Balanced personality, likely to sacrifice modest amount of material, often goes for active defence in the endgame.",
        icon_uri: "bytes://personality_balanced.svg",
    },
    PersonalityProfile {
        name: "Pedrita",
        description: "Pedrita stands for “pawns, defense, restraint”. She plays solid openings and thinks defense first, but don’t be deceived! She can attack all right if position demands it, and with solid pawn play she is a hard nut to crack.",
        icon_uri: "bytes://personality_pedrita.svg",
    },
    PersonalityProfile {
        name: "Preston",
        description: "Mildly materialistic, but fighting for the initiative and close enough to default to avoid unsound plans. Likes to create pressure against enemy pieces. Plays closed openings as white, Slav and Caro-Kann defenses as black. Perhaps the best setup against the weaker engines.",
        icon_uri: "bytes://personality_preston.svg",
    },
    PersonalityProfile {
        name: "Simple",
        description: "Plays without more advanced facets of evaluation function, applying sensible default. Slight preference for exchanging queens, in dead equal positions will go for a draw. Perhaps the most computer-like personality.",
        icon_uri: "bytes://personality_simple.svg",
    },
    PersonalityProfile {
        name: "Spitfire",
        description: "Picture him as a tall man in a brown leather jacket. He likes active play but detests being under attack. Likes keeping queens on the board.",
        icon_uri: "bytes://personality_spitfire.svg",
    },
    PersonalityProfile {
        name: "Strangler",
        description: "Based on Rodent III personality by Brendan J. Norman. Plays boa constrictor style, but has strong preference for attack, likely to sacrifice for positional reasons. Much more temperamental version of Grumpy, very human-like play. May be overoptimistic in endgames with queens.",
        icon_uri: "bytes://personality_strangler.svg",
    },
    PersonalityProfile {
        name: "Swapper",
        description: "A Grandmaster-strength configuration designed to aggressively exchange pieces and simplify the board, resulting in a high draw rate.",
        icon_uri: "bytes://personality_swapper.svg",
    },
];

/// Profiles the engine actually exposes as choices. A similarly named option
/// or a non-combo option is not a Personality selector.
pub fn supported_profiles(declaration: Option<&OptionDecl>) -> Vec<&'static PersonalityProfile> {
    let Some(declaration) = declaration.filter(|decl| {
        decl.name.eq_ignore_ascii_case("Personality") && decl.option_type == OptionType::Combo
    }) else {
        return Vec::new();
    };

    PERSONALITY_PROFILES
        .iter()
        .filter(|profile| declaration.vars.iter().any(|name| name == profile.name))
        .collect()
}

/// Resolve the session's initial value: a valid configured value wins,
/// then a supported UCI default, then the first profile the UI can represent.
pub fn initial_selection(
    supported: &[&'static PersonalityProfile],
    configured: Option<&str>,
    uci_default: Option<&str>,
) -> Option<&'static str> {
    let is_supported = |name: &str| supported.iter().any(|profile| profile.name == name);
    configured
        .filter(|name| is_supported(name))
        .or_else(|| uci_default.filter(|name| is_supported(name)))
        .or_else(|| supported.first().map(|profile| profile.name))
        .map(|name| {
            supported
                .iter()
                .find(|profile| profile.name == name)
                .expect("supported selection has a profile")
                .name
        })
}

/// Committed and draft choices for one app session; this model never writes
/// to user configuration or sends engine commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalitySelection {
    supported: Vec<&'static PersonalityProfile>,
    committed: Option<&'static str>,
    draft: Option<&'static str>,
}

impl PersonalitySelection {
    /// Build picker state from the engine declaration and optional configured
    /// value. Missing or unsupported declarations produce no choices.
    pub fn new(declaration: Option<&OptionDecl>, configured: Option<&str>) -> Self {
        let supported = supported_profiles(declaration);
        let uci_default = declaration
            .filter(|decl| {
                decl.name.eq_ignore_ascii_case("Personality") && decl.option_type == OptionType::Combo
            })
            .and_then(|decl| decl.default.as_deref());
        let initial = initial_selection(&supported, configured, uci_default);
        Self {
            supported,
            committed: initial,
            draft: initial,
        }
    }

    pub fn supported(&self) -> &[&'static PersonalityProfile] {
        &self.supported
    }

    pub fn committed(&self) -> Option<&'static str> {
        self.committed
    }

    pub fn draft(&self) -> Option<&'static str> {
        self.draft
    }

    /// Stage a selectable profile. Unsupported names leave the draft intact.
    pub fn select(&mut self, name: &str) -> bool {
        let Some(profile) = self.supported.iter().find(|profile| profile.name == name) else {
            return false;
        };
        self.draft = Some(profile.name);
        true
    }

    /// Accept the staged value for this session.
    pub fn commit(&mut self) {
        self.committed = self.draft;
    }

    /// Discard pending edits and restore the active session value.
    pub fn cancel(&mut self) {
        self.draft = self.committed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn personality_decl(vars: &[&str], default: Option<&str>) -> OptionDecl {
        OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: default.map(str::to_owned),
            min: None,
            max: None,
            vars: vars.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn metadata_matches_sheet_order_readme_descriptions_and_registered_icons() {
        let expected = [
            ("Amanda", "First and foremost, an attacker; her second consideration is piece activity. Plays gambit openings."),
            ("Ampere", "A sharp, hyper-aggressive attacking style designed to play energetic, high-voltage chess."),
            ("Cloe", "Cloe likes closed positions, pawn storms and sound pawn structure. The only thing she prefers to a closed position is a closed position with a single open file, owned by her rooks. She is a proud practitioner of the French and King’s Indian defenses."),
            ("Deborah", "Picture her as a dark-haired, slender, melancholy woman. She is a defensive player who likes bishops."),
            ("Defender", "Imagine him in an expensive suit, looking more like a CEO than a chess player. Strong, rational, if mildly pessimistic personality. Plays solid openings. Ready to take draw in dead equal positions."),
            ("Dynamic", "A Grandmaster-strength style built around piece mobility, open lines, and active, flexible play."),
            ("Grumpy", "Imagine him as a player already past his prime, disrespectful towards his opponents and still quite dangerous. Grumpy likes restricting enemy movement and attacking, enjoys closed positions and expects to win. Because of his age, he plays mostly not too modern openings (for example, he likes Tarrasch defense)."),
            ("Partisan", "He starts slowly, using openings that do not occupy much space in the center, but don’t be lulled in a false sense of security. Later he goes for a vicious attacks."),
            ("Pawnsacker", "Picture him as a young, up-and-coming grandmaster, who has not yet reached his true potential. Thin, energetic, likes flashy moves a bit too much. He tends to part with his pawns from time to time."),
            ("Balanced", "Balanced personality, likely to sacrifice modest amount of material, often goes for active defence in the endgame."),
            ("Pedrita", "Pedrita stands for “pawns, defense, restraint”. She plays solid openings and thinks defense first, but don’t be deceived! She can attack all right if position demands it, and with solid pawn play she is a hard nut to crack."),
            ("Preston", "Mildly materialistic, but fighting for the initiative and close enough to default to avoid unsound plans. Likes to create pressure against enemy pieces. Plays closed openings as white, Slav and Caro-Kann defenses as black. Perhaps the best setup against the weaker engines."),
            ("Simple", "Plays without more advanced facets of evaluation function, applying sensible default. Slight preference for exchanging queens, in dead equal positions will go for a draw. Perhaps the most computer-like personality."),
            ("Spitfire", "Picture him as a tall man in a brown leather jacket. He likes active play but detests being under attack. Likes keeping queens on the board."),
            ("Strangler", "Based on Rodent III personality by Brendan J. Norman. Plays boa constrictor style, but has strong preference for attack, likely to sacrifice for positional reasons. Much more temperamental version of Grumpy, very human-like play. May be overoptimistic in endgames with queens."),
            ("Swapper", "A Grandmaster-strength configuration designed to aggressively exchange pieces and simplify the board, resulting in a high draw rate."),
        ];

        assert_eq!(PERSONALITY_PROFILES.len(), expected.len());
        for (profile, (name, description)) in PERSONALITY_PROFILES.iter().zip(expected) {
            assert_eq!(profile.name, name);
            assert_eq!(profile.description, description, "{name} README text");
            assert_eq!(
                profile.icon_uri,
                format!("bytes://personality_{}.svg", name.to_ascii_lowercase())
            );
            assert!(profile.icon().is_some(), "{name} has a registered icon");
        }
    }

    #[test]
    fn supported_profiles_intersect_declared_personality_combo_vars() {
        // Arrange: pin the engine's current UCI `Personality` inventory from
        // its combo declaration (the names advertised by Rodent's wasm UCI).
        const ENGINE_PERSONALITIES: &[&str] = &[
            "Amanda",
            "Ampere",
            "Balanced",
            "Cloe",
            "Deborah",
            "Defender",
            "Dynamic",
            "Grumpy",
            "Partisan",
            "Pawnsacker",
            "Pedrita",
            "Preston",
            "Simple",
            "Spitfire",
            "Strangler",
            "Swapper",
        ];
        let declaration = personality_decl(ENGINE_PERSONALITIES, Some("Balanced"));

        // Act: build the list selectable by the picker.
        let supported = supported_profiles(Some(&declaration));

        // Assert: every declared engine alias maps to exactly one registered
        // profile, in the UI's authored sheet order.
        assert_eq!(
            supported
                .iter()
                .map(|profile| profile.name)
                .collect::<Vec<_>>(),
            [
                "Amanda",
                "Ampere",
                "Cloe",
                "Deborah",
                "Defender",
                "Dynamic",
                "Grumpy",
                "Partisan",
                "Pawnsacker",
                "Balanced",
                "Pedrita",
                "Preston",
                "Simple",
                "Spitfire",
                "Strangler",
                "Swapper",
            ]
        );

        // Negative case: unknown engine values are ignored and an omitted
        // supported alias cannot accidentally remain selectable.
        let incomplete = personality_decl(
            &[
                "Unknown",
                "Balanced",
                "Amanda",
                "Ampere",
                "Cloe",
                "Deborah",
                "Defender",
                "Dynamic",
                "Grumpy",
                "Partisan",
                "Pawnsacker",
                "Pedrita",
                "Preston",
                "Simple",
                "Spitfire",
                "Strangler",
            ],
            Some("Balanced"),
        );
        let incomplete_supported = supported_profiles(Some(&incomplete));
        assert_eq!(incomplete_supported.len(), 15);
        assert!(
            incomplete_supported
                .iter()
                .all(|profile| profile.name != "Swapper")
        );
        assert!(supported_profiles(None).is_empty());

        let wrong_name = OptionDecl {
            name: "Other".to_owned(),
            ..declaration.clone()
        };
        assert!(supported_profiles(Some(&wrong_name)).is_empty());
        let wrong_type = OptionDecl {
            option_type: OptionType::String,
            ..declaration
        };
        assert!(supported_profiles(Some(&wrong_type)).is_empty());
    }

    #[test]
    fn initial_selection_prefers_valid_config_then_uses_uci_default() {
        let declaration = personality_decl(&["Dynamic", "Balanced"], Some("Balanced"));
        let supported = supported_profiles(Some(&declaration));

        assert_eq!(
            initial_selection(&supported, Some("Dynamic"), Some("Balanced")),
            Some("Dynamic")
        );
        assert_eq!(
            initial_selection(&supported, Some("Not declared"), Some("Balanced")),
            Some("Balanced")
        );
        assert_eq!(
            initial_selection(&supported, None, Some("Not declared")),
            Some("Dynamic")
        );
        assert_eq!(initial_selection(&supported, None, None), Some("Dynamic"));
    }

    #[test]
    fn unsupported_uci_default_falls_back_to_first_listed_profile() {
        let declaration = personality_decl(&["Unlisted", "Amanda", "Balanced"], Some("Unlisted"));
        let selection = PersonalitySelection::new(Some(&declaration), None);

        assert_eq!(
            selection
                .supported()
                .iter()
                .map(|profile| profile.name)
                .collect::<Vec<_>>(),
            ["Amanda", "Balanced"]
        );
        assert_eq!(selection.committed(), Some("Amanda"));
    }

    #[test]
    fn selection_commits_or_discards_draft_without_persisting_configuration() {
        let declaration = personality_decl(&["Amanda", "Dynamic", "Balanced"], Some("Balanced"));
        let mut selection = PersonalitySelection::new(Some(&declaration), Some("Amanda"));

        assert_eq!(selection.committed(), Some("Amanda"));
        assert!(selection.select("Dynamic"));
        assert_eq!(selection.draft(), Some("Dynamic"));
        assert_eq!(selection.committed(), Some("Amanda"));
        assert!(!selection.select("Undeclared"));
        assert_eq!(selection.draft(), Some("Dynamic"));
        selection.cancel();
        assert_eq!(selection.draft(), Some("Amanda"));
        assert_eq!(selection.committed(), Some("Amanda"));

        assert!(selection.select("Balanced"));
        selection.commit();
        assert_eq!(selection.committed(), Some("Balanced"));
        assert_eq!(selection.draft(), Some("Balanced"));
    }
}
