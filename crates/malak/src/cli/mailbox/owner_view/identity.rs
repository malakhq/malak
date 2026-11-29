//! Resolve labels at the boundary; projections and qualified addresses use IDs.

use super::*;
use std::path::Path;

#[derive(Default)]
pub(super) struct Index {
    names: BTreeMap<String, BTreeSet<String>>,
    ids: BTreeSet<String>,
    paths: BTreeMap<PathBuf, String>,
}

impl Index {
    pub fn read(explicit: Option<&PathBuf>) -> Result<Self, Error> {
        let mut index = Self::default();
        for group in board_names::groups_quiet()? {
            for entry in group.configs() {
                index.add(entry);
            }
        }
        if let Some(path) = explicit {
            index.add(&Entry::read(path.clone()));
        }
        Ok(index)
    }

    fn add(&mut self, entry: &Entry) {
        if let Some(id) = board_names::id(entry) {
            self.ids.insert(id.clone());
            self.names
                .entry(board_names::name(entry))
                .or_default()
                .insert(id.clone());
            self.paths.insert(
                entry
                    .path
                    .canonicalize()
                    .unwrap_or_else(|_| entry.path.clone()),
                id,
            );
        }
    }

    pub fn key(&self, path: &Path) -> String {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        self.paths
            .get(&path)
            .cloned()
            .or_else(|| board_names::id(&Entry::read(path.clone())))
            .unwrap_or_else(|| format!("unavailable:{}", path.display()))
    }

    pub fn unique(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|ids| ids.len() == 1)
    }

    pub fn label(&self, id: &str, name: &str) -> String {
        if self.names.get(name).is_some_and(|ids| ids.len() > 1) && id.len() == 64 {
            format!("{name} ({})", &id[..8])
        } else {
            name.into()
        }
    }

    pub fn resolve(&self, selector: &str) -> Result<String, Error> {
        let ids: Vec<_> = board_names::matching_ids(selector, self.ids.iter().map(String::as_str))
            .into_iter()
            .map(str::to_owned)
            .collect();
        let ids = if ids.is_empty() {
            self.names
                .get(selector)
                .map(|ids| ids.iter().cloned().collect())
                .unwrap_or_default()
        } else {
            ids
        };
        match ids.as_slice() {
            [id] => Ok(id.clone()),
            [] => Err(Error::refused(format!(
                "linked board {selector:?} is not available in this inventory"
            ))),
            _ => Err(Error::refused(format!(
                "ambiguous board {selector:?}; matching IDs:\n{}\nUse a full ID or a unique prefix of at least 8.",
                ids.join("\n")
            ))),
        }
    }

    fn links(line: &str) -> Option<(&str, Vec<calls::Link>)> {
        let (key, value) = line.split_once(": ")?;
        match key {
            "Link" | "Work link" | "Decision" => {
                Some((key, vec![serde_json::from_str(value).ok()?]))
            }
            "Links" => Some((key, serde_json::from_str(value).ok()?)),
            _ => None,
        }
    }

    pub fn ambiguity(&self, text: &str) -> Option<String> {
        let mut issues = BTreeSet::new();
        for line in text.lines().take_while(|line| !line.is_empty()) {
            if let Some((_, links)) = Self::links(line) {
                for link in links {
                    if let Err(error) = self.resolve(&link.0)
                        && error.to_string().starts_with("ambiguous board")
                    {
                        issues.insert(error.to_string());
                    }
                }
            }
        }
        (!issues.is_empty()).then(|| issues.into_iter().collect::<Vec<_>>().join("\n"))
    }

    pub fn normalize(&self, record: &Value) -> Value {
        let mut record = record.clone();
        let mut header = true;
        let lines: Vec<_> = typed::text(&record)
            .split('\n')
            .map(|line| {
                if line.is_empty() {
                    header = false;
                }
                if header {
                    if let Some((key, mut links)) = Self::links(line) {
                        for link in &mut links {
                            if let Ok(id) = self.resolve(&link.0) {
                                link.0 = id;
                            }
                        }
                        let value = if key == "Links" {
                            json!(links)
                        } else {
                            json!(links[0])
                        };
                        return format!("{key}: {value}");
                    }
                    if let Some(name) = line.strip_prefix("Other board: ")
                        && let Ok(id) = self.resolve(name)
                    {
                        return format!("Other board: {id}");
                    }
                }
                line.to_owned()
            })
            .collect();
        record["body"] = json!(lines.join("\n"));
        record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> Index {
        let ids = [
            format!("12345678{}", "a".repeat(56)),
            format!("12345678{}", "b".repeat(56)),
        ];
        Index {
            names: BTreeMap::from([
                ("first".into(), BTreeSet::from([ids[0].clone()])),
                ("same".into(), ids.iter().cloned().collect()),
            ]),
            ids: ids.into_iter().collect(),
            paths: BTreeMap::new(),
        }
    }

    #[test]
    fn id_prefix_resolution_refuses_ambiguity_and_short_prefixes() {
        let index = index();
        assert!(index.resolve("1234567").is_err());
        let error = index.resolve("12345678").unwrap_err().to_string();
        for id in &index.ids {
            assert!(error.contains(id));
        }
        assert!(error.contains("ambiguous board"));
        assert_eq!(
            index.resolve("12345678a").unwrap(),
            *index.ids.first().unwrap()
        );
    }

    #[test]
    fn legacy_links_are_normalized_only_in_projection_input() {
        let index = index();
        let original =
            json!({"body":"Type: call-level\nLink: [\"first\",\"questions\",\"c\",1]\nLevel: red"});
        let normalized = index.normalize(&original);
        assert!(typed::text(&normalized).contains(index.ids.first().unwrap()));
        assert!(typed::text(&original).contains("\"first\""));
    }

    #[test]
    fn ambiguous_legacy_links_keep_their_label_and_list_candidate_ids() {
        let index = index();
        let original =
            json!({"body":"Type: call-level\nLink: [\"same\",\"questions\",\"c\",1]\nLevel: red"});
        assert!(typed::text(&index.normalize(&original)).contains("\"same\""));
        let issue = index.ambiguity(&typed::text(&original)).unwrap();
        for id in &index.ids {
            assert!(issue.contains(id));
        }
    }
}
