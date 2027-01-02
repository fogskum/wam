use std::collections::HashMap;
use std::fs;
use std::path::Path;

use thiserror::Error;

use crate::domain::TocModule;

#[derive(Debug, Error)]
pub enum TocError {
    #[error("could not read {path}: {source}")]
    Read {
        path: String,
        source: std::io::Error,
    },
}

pub fn parse_toc(path: &Path) -> Result<TocModule, TocError> {
    let bytes = fs::read(path).map_err(|source| TocError::Read {
        path: path.display().to_string(),
        source,
    })?;
    let mut warnings = Vec::new();
    let without_bom = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let text = match std::str::from_utf8(without_bom) {
        Ok(text) => text.to_string(),
        Err(error) => {
            warnings.push(format!("Invalid UTF-8 at byte {error}"));
            String::from_utf8_lossy(without_bom).into_owned()
        }
    };

    let mut fields: HashMap<String, Vec<String>> = HashMap::new();
    for (line_index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if !trimmed.starts_with("##") {
            if !trimmed.is_empty() && line_index == 0 {
                warnings.push(format!("Line {} is not a metadata header", line_index + 1));
            }
            continue;
        }
        let Some((key, value)) = trimmed.strip_prefix("##").and_then(|rest| rest.split_once(':')) else {
            warnings.push(format!("Line {} has a malformed metadata header", line_index + 1));
            continue;
        };
        fields
            .entry(key.trim().to_ascii_lowercase())
            .or_default()
            .push(value.trim().to_string());
    }

    let first = |key: &str| fields.get(key).and_then(|values| values.first()).cloned();
    let known = [
        "title", "title-", "author", "version", "interface", "notes", "dependencies",
        "optionaldeps", "optional dependencies", "x-",
    ];
    let unknown_fields: Vec<String> = fields
        .keys()
        .filter(|key| !known.iter().any(|prefix| key.starts_with(prefix)))
        .map(|key| format!("{key}:{}", fields[key].join(";")))
        .collect();

    let split_list = |key: &str| {
        fields
            .get(key)
            .into_iter()
            .flatten()
            .flat_map(|value| value.split(','))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    };

    let mut interfaces: Vec<_> = fields.iter()
        .filter(|(key, _)| key.as_str() == "interface" || key.starts_with("interface-"))
        .collect();
    interfaces.sort_by(|(left, _), (right, _)| left.cmp(right));
    let interface_name = (!interfaces.is_empty()).then(|| interfaces.into_iter()
        .flat_map(|(_, values)| values.iter().map(String::as_str)).collect::<Vec<_>>().join(", "));

    let relative_path = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());

    Ok(TocModule {
        relative_path,
        title: first("title"),
        author: first("author"),
        version: first("version"),
        interface_name,
        notes: first("notes"),
        dependencies: split_list("dependencies"),
        optional_dependencies: split_list("optionaldeps"),
        unknown_fields,
        provider_hints: fields
            .iter()
            .filter(|(key, _)| matches!(key.as_str(), "x-github" | "x-repository" | "x-curse-project-id" | "x-part-of"))
            .map(|(key, values)| (key.clone(), values.clone()))
            .collect(),
        warnings: warnings.into_iter().chain(
            Vec::<String>::new(),
        ).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::parse_toc;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn parses_utf8_bom_and_unknown_fields() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("Test.toc");
        fs::write(
            &path,
            b"\xef\xbb\xbf## Title: Test Add-on\n## Author: Example\n## Version: 1.2.3\n## Interface: 110207\n## Notes: Example notes\n## Dependencies: One, Two\n## OptionalDeps: Three\n## Custom-Field: kept\n",
        )
        .unwrap();

        let module = parse_toc(&path).unwrap();
        assert_eq!(module.title.as_deref(), Some("Test Add-on"));
        assert_eq!(module.author.as_deref(), Some("Example"));
        assert_eq!(module.interface_name.as_deref(), Some("110207"));
        assert_eq!(module.dependencies, vec!["One", "Two"]);
        assert_eq!(module.optional_dependencies, vec!["Three"]);
        assert!(module.unknown_fields.iter().any(|field| field.starts_with("custom-field")));
    }

    #[test]
    fn reports_malformed_headers_and_invalid_utf8() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("Broken.toc");
        fs::write(&path, b"not metadata\n## Broken\n\xff").unwrap();

        let module = parse_toc(&path).unwrap();
        assert!(!module.warnings.is_empty());
    }
}
