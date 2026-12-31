use std::{collections::HashMap, path::Path};

use nitrolaunch::instance_crate::template::{ComponentMergeMode, TemplateComponent};

pub fn make_component(path: &str, merge_mode: ComponentMergeMode, hash: &str) -> TemplateComponent {
	TemplateComponent {
		path: path.to_owned(),
		format: "file".to_owned(),
		plugin: None,
		name: None,
		merge_mode: Some(merge_mode),
		hash: hash.to_owned(),
		side: None,
	}
}

pub fn assert_directory_contents(
	directory: &Path,
	expected: &HashMap<&str, &str>,
) -> anyhow::Result<()> {
	if !directory.exists() {
		if expected.is_empty() {
			return Ok(());
		}
		anyhow::bail!("Expected directory does not exist: {}", directory.display());
	}
	let mut actual = HashMap::new();
	let mut pending = vec![Path::new("").to_path_buf()];
	while let Some(relative_dir) = pending.pop() {
		for entry in std::fs::read_dir(directory.join(&relative_dir))? {
			let entry = entry?;
			let relative = relative_dir.join(entry.file_name());
			if entry.file_type()?.is_dir() {
				pending.push(relative);
			} else {
				actual.insert(
					relative.to_string_lossy().to_string(),
					std::fs::read_to_string(entry.path())?,
				);
			}
		}
	}
	let expected: HashMap<_, _> = expected
		.iter()
		.map(|(path, contents)| (path.to_string(), contents.to_string()))
		.collect();
	if actual != expected {
		anyhow::bail!("Directory contents differ. Expected {expected:?}, got {actual:?}");
	}
	Ok(())
}
