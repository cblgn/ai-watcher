//! Interprétation de robots.txt selon la RFC 9309.
//!
//! Les groupes dont le `user-agent` correspond au jeton produit du collecteur sont
//! retenus, à défaut ceux de `*`. La règle la plus longue qui correspond l'emporte ;
//! à longueur égale, `allow` l'emporte. Les motifs acceptent `*` et `$`.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Robots {
    groups: Vec<Group>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Group {
    agents: Vec<String>,
    rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    allow: bool,
    pattern: String,
}

impl Robots {
    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut groups: Vec<Group> = Vec::new();
        let mut current = Group::default();
        let mut last_was_agent = false;

        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "user-agent" => {
                    if !last_was_agent && !current.agents.is_empty() {
                        groups.push(std::mem::take(&mut current));
                    }
                    current.agents.push(value.to_ascii_lowercase());
                    last_was_agent = true;
                }
                "allow" | "disallow" => {
                    last_was_agent = false;
                    if current.agents.is_empty() || value.is_empty() {
                        continue;
                    }
                    current.rules.push(Rule {
                        allow: key == "allow",
                        pattern: normalize(value),
                    });
                }
                _ => last_was_agent = false,
            }
        }
        if !current.agents.is_empty() {
            groups.push(current);
        }
        Self { groups }
    }

    /// `path` : chemin et requête de l'URL (`/blog/?page=2`).
    pub fn is_allowed(&self, product_token: &str, path: &str) -> bool {
        if path == "/robots.txt" {
            return true;
        }
        let path = normalize(path);
        let path = path.as_str();
        let token = product_token.to_ascii_lowercase();
        let specific: Vec<&Group> = self
            .groups
            .iter()
            .filter(|g| g.agents.iter().any(|a| a != "*" && *a == token))
            .collect();
        let groups = if specific.is_empty() {
            self.groups
                .iter()
                .filter(|g| g.agents.iter().any(|a| a == "*"))
                .collect()
        } else {
            specific
        };

        let mut best: Option<(usize, bool)> = None;
        for rule in groups.iter().flat_map(|g| &g.rules) {
            if pattern_matches(&rule.pattern, path) {
                let length = rule.pattern.len();
                best = match best {
                    Some((l, allow)) if l > length || (l == length && allow) => Some((l, allow)),
                    _ => Some((length, rule.allow)),
                };
            }
        }
        best.is_none_or(|(_, allow)| allow)
    }
}

/// Forme canonique commune aux motifs et aux chemins (RFC 9309 §2.2.2) : octets non ASCII
/// encodés, caractères non réservés décodés, séquences `%xx` en majuscules.
fn normalize(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && let Some(decoded) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            if decoded.is_ascii_alphanumeric() || matches!(decoded, b'-' | b'.' | b'_' | b'~') {
                out.push(decoded as char);
            } else {
                out.push_str(&format!("%{decoded:02X}"));
            }
            i += 3;
        } else if b >= 0x80 {
            out.push_str(&format!("%{b:02X}"));
            i += 1;
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    out
}

fn pattern_matches(pattern: &str, path: &str) -> bool {
    let (pattern, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = path.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    for (index, part) in parts.iter().enumerate() {
        let is_last = index == parts.len() - 1;
        if is_last && anchored {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(pos) => rest = &rest[pos + part.len()..],
            None => return false,
        }
    }
    !anchored || rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    const UA: &str = "agentic-observatory";

    #[test]
    fn empty_or_missing_rules_allow_everything() {
        assert!(Robots::parse("").is_allowed(UA, "/anything"));
        assert!(Robots::parse("User-agent: *\nDisallow:\n").is_allowed(UA, "/anything"));
    }

    #[test]
    fn specific_group_overrides_wildcard() {
        let robots = Robots::parse(
            "User-agent: *\nDisallow: /\n\nUser-agent: Agentic-Observatory\nAllow: /\nDisallow: /private\n",
        );
        assert!(robots.is_allowed(UA, "/blog"));
        assert!(!robots.is_allowed(UA, "/private/x"));
        assert!(!robots.is_allowed("other-bot", "/blog"));
    }

    #[test]
    fn longest_match_wins_and_allow_wins_ties() {
        let robots = Robots::parse(
            "User-agent: *\nDisallow: /docs\nAllow: /docs/public\nAllow: /x\nDisallow: /x\n",
        );
        assert!(!robots.is_allowed(UA, "/docs/secret"));
        assert!(robots.is_allowed(UA, "/docs/public/page"));
        assert!(robots.is_allowed(UA, "/x"));
    }

    #[test]
    fn wildcards_and_end_anchor() {
        let robots = Robots::parse("User-agent: *\nDisallow: /*.pdf$\nDisallow: /search*q=\n");
        assert!(!robots.is_allowed(UA, "/files/a.pdf"));
        assert!(robots.is_allowed(UA, "/files/a.pdf?download=1"));
        assert!(!robots.is_allowed(UA, "/search?lang=fr&q=agents"));
        assert!(robots.is_allowed(UA, "/search?lang=fr"));
    }

    #[test]
    fn consecutive_user_agents_share_a_group_and_comments_are_ignored() {
        let robots =
            Robots::parse("User-agent: a\nUser-agent: *  # tous\nDisallow: /tmp # temporaire\n");
        assert!(!robots.is_allowed(UA, "/tmp/file"));
        assert!(robots.is_allowed(UA, "/robots.txt"));
    }

    #[test]
    fn leading_byte_order_mark_is_ignored() {
        assert!(!Robots::parse("\u{feff}User-agent: *\nDisallow: /\n").is_allowed(UA, "/x"));
    }

    #[test]
    fn paths_and_patterns_are_compared_after_percent_normalisation() {
        let robots =
            Robots::parse("User-agent: *\nDisallow: /café\nDisallow: /%7Euser\nDisallow: /a%2fb\n");
        assert!(!robots.is_allowed(UA, "/caf%C3%A9/menu"));
        assert!(!robots.is_allowed(UA, "/caf%c3%a9"));
        assert!(!robots.is_allowed(UA, "/~user/page"));
        assert!(!robots.is_allowed(UA, "/a%2Fb"));
        assert!(
            robots.is_allowed(UA, "/a/b"),
            "un `/` encodé n'est pas un séparateur"
        );
    }
}
