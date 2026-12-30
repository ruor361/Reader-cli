//! OPDS navigation feeds are separate from acquisition feeds.
use super::{child_text, ensure_same_origin, NetworkClient, RemoteBook, ATOM};
use anyhow::{bail, ensure, Context, Result};
use reqwest::Url;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub key: String,
    pub title: String,
}

impl Collection {
    pub fn is_rated(&self) -> bool {
        let title = self.title.to_lowercase();
        self.key.starts_with("magic:")
            && ["highly rated", "高分", "高价值", "高評分", "高评分"]
                .iter()
                .any(|s| title.contains(s))
    }
}

pub fn resolve<'a>(choices: &'a [Collection], name: &str) -> Result<&'a Collection> {
    let key = name.trim();
    if let Some(c) = choices.iter().find(|c| c.key == key) {
        return Ok(c);
    }
    ensure!(!key.is_empty(), "Specify a collection");
    let needle = key.to_lowercase();
    let mut matches = choices.iter().filter(|c| {
        if matches!(key, "rated" | "高分" | "高价值") {
            c.is_rated()
        } else {
            c.title.to_lowercase().contains(&needle)
        }
    });
    let found = matches
        .next()
        .context("Shelf unavailable. Run reader network shelves to see visible shelves.")?;
    ensure!(
        matches.next().is_none(),
        "Ambiguous shelf. Select its key from reader network shelves."
    );
    Ok(found)
}

fn parse_index(
    bytes: &[u8],
    url: &Url,
    kind: &str,
    root: &str,
) -> Result<(Vec<Collection>, Option<Url>)> {
    let xml = std::str::from_utf8(bytes)?;
    let doc = roxmltree::Document::parse(xml).context("Invalid CWA shelf feed")?;
    let feed = doc.root_element();
    ensure!(
        feed.has_tag_name((ATOM, "feed")),
        "Expected an OPDS shelf index"
    );
    let prefix = format!(
        "{root}/{}/",
        if kind == "magic" {
            "magicshelf"
        } else {
            "shelf"
        }
    );
    let mut items = Vec::new();
    for entry in feed.children().filter(|n| n.has_tag_name((ATOM, "entry"))) {
        let Some(href) = entry
            .children()
            .find(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some("subsection"))
            .and_then(|n| n.attribute("href"))
        else {
            continue;
        };
        let target = url.join(href)?;
        ensure_same_origin(url, &target)?;
        let Some(id) = target.path().trim_end_matches('/').strip_prefix(&prefix) else {
            continue;
        };
        let id = id.parse::<u64>().context("Invalid CWA shelf ID")?;
        let title = child_text(entry, "title")
            .unwrap_or("Untitled")
            .replace(char::is_control, " ");
        items.push(Collection {
            key: format!("{kind}:{id}"),
            title,
        });
    }
    let next = feed
        .children()
        .find(|n| n.has_tag_name((ATOM, "link")) && n.attribute("rel") == Some("next"))
        .and_then(|n| n.attribute("href"))
        .map(|h| url.join(h))
        .transpose()?;
    if let Some(next) = &next {
        ensure_same_origin(url, next)?;
        ensure!(
            next.path() == url.path(),
            "Unexpected CWA shelf index continuation"
        );
    }
    Ok((items, next))
}

impl NetworkClient {
    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut items = vec![
            Collection {
                key: "new".into(),
                title: "最近上新 · Newest 50".into(),
            },
            Collection {
                key: "all".into(),
                title: "全部书籍 · All books".into(),
            },
        ];
        let mut seen = HashSet::new();
        let root = self.base.path().trim_end_matches('/');
        for (kind, index) in [("magic", "magicshelfindex"), ("shelf", "shelfindex")] {
            let mut url = self.base.clone();
            url.set_path(&format!("{root}/{index}"));
            let mut visited = HashSet::new();
            loop {
                ensure!(
                    visited.len() < 100 && visited.insert(url.clone()),
                    "Shelf index pagination loop"
                );
                let response = self.get(url.clone())?;
                if response.status() == reqwest::StatusCode::NOT_FOUND && visited.len() == 1 {
                    break;
                }
                let data =
                    super::read_bounded(super::check_status(response)?, super::MAX_FEED_BYTES)?;
                let (page, next) = parse_index(&data, &url, kind, root)?;
                let before = items.len();
                items.extend(page.into_iter().filter(|s| seen.insert(s.key.clone())));
                let Some(more) = next else { break };
                if items.len() == before {
                    break;
                }
                url = more;
            }
        }
        items.sort_by_key(|c| {
            if c.is_rated() {
                0
            } else if c.key == "new" {
                1
            } else if c.key == "all" {
                3
            } else {
                2
            }
        });
        Ok(items)
    }

    pub fn collection_books(&self, key: &str) -> Result<Vec<RemoteBook>> {
        let mut url = self.base.clone();
        let root = url.path().trim_end_matches('/');
        match key {
            "all" => return self.books(),
            "new" => url.set_path(&format!("{root}/new")),
            other => {
                let Some((kind, id)) = other.split_once(':') else {
                    bail!("Invalid collection key")
                };
                let path = match kind {
                    "magic" => "magicshelf",
                    "shelf" => "shelf",
                    _ => bail!("Unsupported collection"),
                };
                let id = id.parse::<u64>().context("Invalid shelf ID")?;
                url.set_path(&format!("{root}/{path}/{id}"));
            }
        }
        self.collect_books(url, if key == "new" { 50 } else { usize::MAX })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feed(path: &str) -> String {
        format!(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><title>⭐ Highly Rated (Magic) (Public)</title><link rel="subsection" href="{path}"/></entry><link rel="next" href="?offset=20"/></feed>"#
        )
    }
    #[test]
    fn cwa_indices_preserve_prefix_and_reject_foreign_links() {
        let url = Url::parse("https://home.test/books/opds/magicshelfindex").unwrap();
        let parse = |path| parse_index(feed(path).as_bytes(), &url, "magic", "/books/opds");
        let (shelves, next) = parse("/books/opds/magicshelf/37").unwrap();
        assert_eq!(resolve(&shelves, "rated").unwrap().key, "magic:37");
        assert_eq!(resolve(&shelves, "高分").unwrap().key, "magic:37");
        assert_eq!(next.unwrap().query(), Some("offset=20"));
        assert!(parse("https://else.test/books/opds/magicshelf/37").is_err());
        assert!(parse("/books/opds/shelf/37").unwrap().0.is_empty());
        let (regular, _) = parse_index(
            feed("/books/opds/shelf/7").as_bytes(),
            &url,
            "shelf",
            "/books/opds",
        )
        .unwrap();
        assert_eq!(resolve(&regular, "shelf:7").unwrap().key, "shelf:7");
        assert!(resolve(&regular, "rated").is_err());
    }
}
