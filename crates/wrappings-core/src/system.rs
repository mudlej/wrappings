use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct System {
    pub id: String,
    pub like: Vec<String>,
    pub variant: String,
    pub name: String,
}

impl System {
    pub fn read(root: &Path) -> Self {
        let text = ["etc/os-release", "usr/lib/os-release"]
            .iter()
            .find_map(|file| std::fs::read_to_string(root.join(file)).ok())
            .unwrap_or_default();
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Self {
        let mut system = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['"', '\'']);
            match key.trim() {
                "ID" => system.id = value.to_lowercase(),
                "ID_LIKE" => {
                    system.like = value.split_whitespace().map(str::to_lowercase).collect();
                }
                "VARIANT_ID" => system.variant = value.to_lowercase(),
                "PRETTY_NAME" => system.name = value.to_owned(),
                _ => {}
            }
        }
        if system.name.is_empty() {
            system.name = "this system".to_owned();
        }
        system
    }

    pub fn is_like(&self, family: &str) -> bool {
        self.id == family || self.like.iter().any(|like| like == family)
    }
}
