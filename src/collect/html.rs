//! Stratégie `html_list` : page listant des entrées, extraites par sélecteurs CSS.
//!
//! Fragile par nature : une refonte du site casse les sélecteurs. Préférer des attributs
//! stables (`data-*`) aux classes générées, et surveiller l'alerte « 0 entrée ».

use scraper::{ElementRef, Html, Selector};

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::collapse_whitespace;

use super::ExtractError;

pub struct HtmlSelectors<'a> {
    pub item: &'a str,
    pub title: &'a str,
    pub link: &'a str,
    pub date: Option<&'a str>,
    /// Format `strftime` de la date affichée (ex. `%b %d, %Y`) ; ignoré si `datetime` est présent.
    pub date_format: Option<&'a str>,
    /// Texte de l'entrée ; par défaut tout le texte de l'élément.
    pub summary: Option<&'a str>,
}

/// Vérifie qu'un sélecteur CSS est valide (utilisé aussi par `sources validate`).
pub fn parse_selector(selector: &str) -> Result<Selector, ExtractError> {
    Selector::parse(selector)
        .map_err(|e| ExtractError::Parse(format!("sélecteur CSS invalide « {selector} » : {e}")))
}

pub fn extract(
    body: &[u8],
    selectors: &HtmlSelectors<'_>,
    kind: ContentKind,
) -> Result<Vec<RawItem>, ExtractError> {
    let item_sel = parse_selector(selectors.item)?;
    let title_sel = parse_selector(selectors.title)?;
    let link_sel = parse_selector(selectors.link)?;
    let date_sel = selectors.date.map(parse_selector).transpose()?;
    let summary_sel = selectors.summary.map(parse_selector).transpose()?;

    let html = Html::parse_document(&String::from_utf8_lossy(body));
    let mut items = Vec::new();
    for element in html.select(&item_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .map(|e| text_of(&e))
            .unwrap_or_default();
        let link = element
            .select(&link_sel)
            .next()
            .or_else(|| element.value().attr("href").map(|_| element))
            .and_then(|e| e.value().attr("href"))
            .map(str::to_owned);
        let Some(url) = link else {
            continue;
        };
        let published_at = date_sel
            .as_ref()
            .and_then(|sel| element.select(sel).next())
            .and_then(|e| parse_date(&e, selectors.date_format));
        let text = match &summary_sel {
            Some(sel) => element
                .select(sel)
                .map(|e| text_of(&e))
                .collect::<Vec<_>>()
                .join(" "),
            None => text_of(&element),
        };
        items.push(RawItem {
            url,
            external_id: None,
            title,
            kind,
            published_at,
            updated_at: None,
            text,
            author: None,
        });
    }
    Ok(items)
}

fn text_of(element: &ElementRef<'_>) -> String {
    collapse_whitespace(&element.text().collect::<Vec<_>>().join(" "))
}

/// `datetime` (RFC 3339 ou date) si présent, sinon le texte selon `format`.
fn parse_date(element: &ElementRef<'_>, format: Option<&str>) -> Option<String> {
    if let Some(value) = element.value().attr("datetime") {
        if let Some(ts) = crate::pipeline::normalize::parse_date(value) {
            return Some(ts);
        }
        if let Ok(date) = value.trim().parse::<jiff::civil::Date>() {
            return Some(format!("{date}T00:00:00Z"));
        }
    }
    let format = format?;
    let text = text_of(element);
    let date = jiff::fmt::strtime::parse(format, &text)
        .ok()?
        .to_date()
        .ok()?;
    Some(format!("{date}T00:00:00Z"))
}
