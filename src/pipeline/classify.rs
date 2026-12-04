//! Classification déterministe par règles (`config/topics.toml`).
//!
//! Un thème est attribué si l'un de ses mots-clés apparaît comme mot entier (insensible
//! à la casse) dans le titre ou le texte, ou si l'URL contient l'un de ses motifs. Les
//! thèmes déclarés par la source s'ajoutent. Chaque attribution garde sa preuve.

use crate::config::TopicConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicMatch {
    pub topic_id: String,
    /// `keyword:<mot>`, `url:<motif>` ou `source:<id>`.
    pub evidence: String,
}

pub struct Classifier {
    rules: Vec<Rule>,
}

struct Rule {
    topic_id: String,
    /// `(mot-clé, sensible à la casse)`.
    keywords: Vec<(String, bool)>,
    url_patterns: Vec<String>,
}

impl Classifier {
    /// Un mot-clé contenant une majuscule est sensible à la casse : `Cursor` désigne
    /// l'éditeur, pas le curseur d'un terminal.
    pub fn new(topics: &[TopicConfig]) -> Self {
        Self {
            rules: topics
                .iter()
                .map(|t| Rule {
                    topic_id: t.id.clone(),
                    keywords: t
                        .keywords
                        .iter()
                        .map(|k| {
                            let k = k.trim();
                            (k.to_owned(), k.chars().any(char::is_uppercase))
                        })
                        .collect(),
                    url_patterns: t.url_patterns.iter().map(|p| p.to_lowercase()).collect(),
                })
                .collect(),
        }
    }

    pub fn classify(
        &self,
        title: &str,
        text: &str,
        url: &str,
        source_id: &str,
        source_topics: &[String],
    ) -> Vec<TopicMatch> {
        let original = format!("{title}\n{text}");
        let lower = original.to_lowercase();
        let url = url.to_lowercase();
        let mut matches: Vec<TopicMatch> = Vec::new();
        for rule in &self.rules {
            let evidence = rule
                .url_patterns
                .iter()
                .find(|p| url.contains(p.as_str()))
                .map(|p| format!("url:{p}"))
                .or_else(|| {
                    rule.keywords
                        .iter()
                        .find(|(k, case_sensitive)| {
                            contains_word(if *case_sensitive { &original } else { &lower }, k)
                        })
                        .map(|(k, _)| format!("keyword:{k}"))
                });
            if let Some(evidence) = evidence {
                matches.push(TopicMatch {
                    topic_id: rule.topic_id.clone(),
                    evidence,
                });
            }
        }
        for topic in source_topics {
            if !matches.iter().any(|m| &m.topic_id == topic) {
                matches.push(TopicMatch {
                    topic_id: topic.clone(),
                    evidence: format!("source:{source_id}"),
                });
            }
        }
        matches
    }
}

/// `needle` présent comme mot entier : pas de lettre ni de chiffre juste avant ou après.
fn contains_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let begin = start + pos;
        let end = begin + needle.len();
        let before_ok = haystack[..begin]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = begin + haystack[begin..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::TopicKind;

    fn topic(id: &str, keywords: &[&str], urls: &[&str]) -> TopicConfig {
        TopicConfig {
            id: id.into(),
            label_fr: id.into(),
            kind: TopicKind::Practice,
            parent: None,
            core: true,
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            url_patterns: urls.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn whole_words_only() {
        assert!(contains_word("using mcp servers", "mcp"));
        assert!(contains_word("(mcp)", "mcp"));
        assert!(!contains_word("mcpx is not it", "mcp"));
        assert!(!contains_word("hooksmith", "hooks"));
        assert!(contains_word("edit agents.md files", "agents.md"));
        assert!(contains_word("café mcp", "mcp"));
        assert!(!contains_word("émcp", "mcp"), "lettre accentuée avant");
    }

    #[test]
    fn keywords_with_capitals_are_case_sensitive() {
        let classifier = Classifier::new(&[topic("cursor", &["Cursor"], &[])]);
        assert_eq!(
            classifier
                .classify("Agents with Cursor", "", "", "s", &[])
                .len(),
            1
        );
        assert!(
            classifier
                .classify("Move the cursor up", "", "", "s", &[])
                .is_empty()
        );
    }

    #[test]
    fn rules_record_their_evidence_and_source_topics_are_added() {
        let classifier = Classifier::new(&[
            topic("mcp", &["model context protocol", "mcp"], &[]),
            topic("codex", &["codex"], &["github.com/openai/codex"]),
            topic("hooks", &["hooks"], &[]),
        ]);
        let matches = classifier.classify(
            "New MCP features",
            "Supports the Model Context Protocol.",
            "https://github.com/openai/codex/releases/tag/x",
            "src",
            &["hooks".to_owned()],
        );
        assert_eq!(
            matches,
            vec![
                TopicMatch {
                    topic_id: "mcp".into(),
                    evidence: "keyword:model context protocol".into()
                },
                TopicMatch {
                    topic_id: "codex".into(),
                    evidence: "url:github.com/openai/codex".into()
                },
                TopicMatch {
                    topic_id: "hooks".into(),
                    evidence: "source:src".into()
                },
            ]
        );
    }
}
