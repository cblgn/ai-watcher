//! Types du domaine. Aucune dépendance d'I/O (ni réseau, ni base de données).

use std::fmt;
use std::time::Duration;

/// Énumération dont la représentation texte est identique en TOML, en base et dans l'export.
macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

str_enum! {
    /// Niveau de confiance d'une source. Un contenu `Community` n'est jamais présenté comme un fait.
    TrustLevel {
        Primary => "primary",
        Secondary => "secondary",
        Community => "community",
    }
}

str_enum! {
    /// Nature de la source (champ `type` de la spécification).
    SourceKind {
        RssAtom => "rss_atom",
        GithubReleases => "github_releases",
        GithubChangelog => "github_changelog",
        GithubSearch => "github_search",
        Blog => "blog",
        ChangelogHtml => "changelog_html",
        SpecializedSite => "specialized_site",
        Community => "community",
    }
}

str_enum! {
    SourceCategory {
        Official => "official",
        EngineeringBlog => "engineering_blog",
        Practitioner => "practitioner",
        Media => "media",
        Community => "community",
        Project => "project",
    }
}

str_enum! {
    TopicKind {
        Tool => "tool",
        Practice => "practice",
        Domain => "domain",
    }
}

str_enum! {
    /// Nature d'un contenu, utilisée par le score et l'affichage.
    /// `ReleasePatch` : correctif ou pré-version, signal faible regroupé à l'affichage.
    ContentKind {
        Post => "post",
        Release => "release",
        ReleasePatch => "release_patch",
        ChangelogEntry => "changelog_entry",
        Discussion => "discussion",
        Doc => "doc",
        Project => "project",
    }
}

/// Fréquence de collecte, écrite `<nombre><unité>` avec l'unité `m`, `h`, `d` ou `w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateFrequency(Duration);

impl UpdateFrequency {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let Some(unit) = text.chars().last() else {
            return Err("fréquence vide".to_owned());
        };
        let seconds_per_unit = match unit {
            'm' => 60,
            'h' => 3_600,
            'd' => 86_400,
            'w' => 604_800,
            _ => {
                return Err(format!(
                    "unité inconnue dans « {text} » (attendu : m, h, d ou w)"
                ));
            }
        };
        let amount: u64 = text[..text.len() - unit.len_utf8()]
            .parse()
            .map_err(|_| format!("nombre invalide dans « {text} »"))?;
        if amount == 0 {
            return Err(format!("« {text} » : la fréquence doit être positive"));
        }
        Ok(Self(Duration::from_secs(amount * seconds_per_unit)))
    }

    pub fn as_duration(self) -> Duration {
        self.0
    }
}

/// Entrée brute extraite d'une source, avant normalisation et déduplication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawItem {
    /// URL de l'entrée, éventuellement relative à la page collectée.
    pub url: String,
    /// Identifiant stable fourni par la source (guid RSS, id Atom, id de release).
    pub external_id: Option<String>,
    pub title: String,
    pub kind: ContentKind,
    /// RFC 3339 UTC.
    pub published_at: Option<String>,
    pub updated_at: Option<String>,
    /// Texte utile (résumé ou contenu), sans balisage.
    pub text: String,
    pub author: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_units() {
        assert_eq!(
            UpdateFrequency::parse("30m")
                .unwrap()
                .as_duration()
                .as_secs(),
            1_800
        );
        assert_eq!(
            UpdateFrequency::parse("6h")
                .unwrap()
                .as_duration()
                .as_secs(),
            21_600
        );
        assert_eq!(
            UpdateFrequency::parse("1d")
                .unwrap()
                .as_duration()
                .as_secs(),
            86_400
        );
        assert_eq!(
            UpdateFrequency::parse("2w")
                .unwrap()
                .as_duration()
                .as_secs(),
            1_209_600
        );
    }

    #[test]
    fn rejects_invalid_frequencies() {
        for bad in ["", "d", "0d", "1y", "-1d", "1.5h", "daily"] {
            assert!(
                UpdateFrequency::parse(bad).is_err(),
                "{bad:?} devrait être refusé"
            );
        }
    }
}
