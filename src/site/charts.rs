//! Graphiques SVG générés à la compilation (Phase 6 : volume par thème et par mois, sans JS).

use std::collections::BTreeMap;

use rusqlite::Connection;

use super::SiteError;

/// Génère un histogramme SVG statique (volume d'articles par mois) et un tableau des volumes par thème.
pub fn build_trends_svg(conn: &Connection) -> Result<TrendsData, SiteError> {
    let mut monthly: BTreeMap<String, usize> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT substr(COALESCE(published_at, first_seen_at), 1, 7) AS ym, COUNT(*)
             FROM articles
             GROUP BY ym
             ORDER BY ym ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (ym, count) = row?;
            if ym.len() == 7 {
                monthly.insert(ym, count as usize);
            }
        }
    }

    let mut by_topic: Vec<TopicVolume> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.label_fr, COUNT(DISTINCT at.article_id) AS cnt
             FROM topics t
             JOIN article_topics at ON at.topic_id = t.id
             GROUP BY t.id, t.label_fr
             ORDER BY cnt DESC, t.id ASC
             LIMIT 15",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TopicVolume {
                id: r.get(0)?,
                label_fr: r.get(1)?,
                count: r.get::<_, i64>(2)? as usize,
            })
        })?;
        for row in rows {
            by_topic.push(row?);
        }
    }

    let monthly_svg = render_monthly_bar_svg(&monthly);
    let topics_svg = render_topics_bar_svg(&by_topic);
    Ok(TrendsData {
        monthly_svg,
        topics_svg,
        by_topic,
    })
}

pub struct TrendsData {
    pub monthly_svg: String,
    pub topics_svg: String,
    pub by_topic: Vec<TopicVolume>,
}

pub struct TopicVolume {
    pub id: String,
    pub label_fr: String,
    pub count: usize,
}

fn render_monthly_bar_svg(monthly: &BTreeMap<String, usize>) -> String {
    if monthly.is_empty() {
        return String::new();
    }
    let max_val = monthly.values().copied().max().unwrap_or(1).max(1);
    let bar_w = 48usize;
    let gap = 14usize;
    let pad_x = 24usize;
    let chart_h = 140usize;
    let width = (pad_x * 2 + monthly.len() * (bar_w + gap)).max(320);
    let height = chart_h + 56;

    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="100%" role="img" aria-label="Volume d'articles par mois">"#
    );
    svg.push_str("<title>Volume d'articles par mois</title>");
    for (idx, (ym, count)) in monthly.iter().enumerate() {
        let h = ((*count * chart_h) / max_val).max(if *count > 0 { 2 } else { 0 });
        let x = pad_x + idx * (bar_w + gap);
        let y = 20 + (chart_h - h);
        svg.push_str(&format!(
            r#"<rect x="{x}" y="{y}" width="{bar_w}" height="{h}" rx="3" fill="currentColor" opacity="0.75"/>"#
        ));
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" text-anchor="middle" font-size="11" fill="currentColor">{count}</text>"#,
            x + bar_w / 2,
            y.saturating_sub(4)
        ));
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" text-anchor="middle" font-size="10" fill="currentColor">{}</text>"#,
            x + bar_w / 2,
            chart_h + 38,
            escape_xml(ym)
        ));
    }
    svg.push_str("</svg>");
    svg
}

fn render_topics_bar_svg(topics: &[TopicVolume]) -> String {
    if topics.is_empty() {
        return String::new();
    }
    let max_val = topics.iter().map(|t| t.count).max().unwrap_or(1).max(1);
    let row_h = 26usize;
    let label_w = 220usize;
    let bar_max_w = 340usize;
    let width = label_w + bar_max_w + 60;
    let height = topics.len() * row_h + 16;

    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="100%" role="img" aria-label="Volume d'articles par thème">"#
    );
    svg.push_str("<title>Volume d'articles par thème</title>");
    for (idx, t) in topics.iter().enumerate() {
        let y = 8 + idx * row_h;
        let w = (t.count * bar_max_w) / max_val;
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" text-anchor="end" font-size="12" fill="currentColor">{}</text>"#,
            label_w - 10,
            y + 15,
            escape_xml(&t.label_fr)
        ));
        svg.push_str(&format!(
            r#"<rect x="{label_w}" y="{}" width="{}" height="16" rx="3" fill="currentColor" opacity="0.75"/>"#,
            y + 3,
            w.max(2)
        ));
        svg.push_str(&format!(
            r#"<text x="{}" y="{}" font-size="11" fill="currentColor">{}</text>"#,
            label_w + w.max(2) + 6,
            y + 15,
            t.count
        ));
    }
    svg.push_str("</svg>");
    svg
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
