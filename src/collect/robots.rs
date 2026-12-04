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
                        pattern: value.to_owned(),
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
}
