use std::{
	collections::BTreeSet,
	fs::File,
	io::BufReader,
	path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use nitro_core::io::files::{create_leading_dirs, create_leading_dirs_async};
use nitro_instance::template::{
	ComponentApplyMode, ComponentEditMode, ComponentInfo, ComponentLocation, ComponentMergeMode,
	DiscoveredComponent, TemplateComponent,
};
use nitro_plugin::hook::hooks::{ComponentContents, ComponentEdit};
use nitro_shared::{NitroIcon, io::check_path, java_args::MemoryNum};
use tar::Archive;

/// Special hash for pretemplate components that were skipped and not stored.
/// Used for removal logic later without using extra storage space.
static SKIPPED_HASH: &str = "SKIPPED";

static FILE_ICON_ASSOCIATIONS: &[(&str, NitroIcon)] = &[
	("txt", NitroIcon::File),
	("json", NitroIcon::CurlyBraces),
	("xml", NitroIcon::CurlyBraces),
	("yml", NitroIcon::CurlyBraces),
	("yaml", NitroIcon::CurlyBraces),
	("toml", NitroIcon::CurlyBraces),
	("properties", NitroIcon::Properties),
	("ini", NitroIcon::Properties),
	("cfg", NitroIcon::Properties),
	("conf", NitroIcon::Properties),
	("zip", NitroIcon::Box),
	("jar", NitroIcon::Box),
	("tar", NitroIcon::Box),
	("gz", NitroIcon::Box),
	("png", NitroIcon::Picture),
	("jpg", NitroIcon::Picture),
	("jpeg", NitroIcon::Picture),
	("gif", NitroIcon::Picture),
	("bmp", NitroIcon::Picture),
];

static EDITABLE_FILES: &[&str] = &[
	"txt",
	"json",
	"xml",
	"yml",
	"yaml",
	"toml",
	"properties",
	"ini",
	"cfg",
	"conf",
	"log",
];

pub async fn apply(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<Option<TemplateComponent>> {
	if apply_mode == ComponentApplyMode::Save {
		let hash = store_file(component, src_dir, dest_dir)
			.await
			.with_context(|| {
				format!(
					"Failed to store component at {:?} from source {:?}",
					dest_dir, src_dir
				)
			})?;
		let mut new_component = component.clone();
		new_component.set_hash_hex(&hash);
		return Ok(Some(new_component));
	}

	let merge_mode = component.merge_mode.unwrap_or(ComponentMergeMode::Skip);

	match apply_mode {
		ComponentApplyMode::Save => unreachable!(),
		ComponentApplyMode::Restore => {
			restore_file(component, src_dir, dest_dir, merge_mode, true).await
		}
		ComponentApplyMode::TransferStorage => {
			let (is_dir, src) = match apply_mode.source_location() {
				ComponentLocation::Storage => storage_component_path(component, src_dir),
				ComponentLocation::Instance => {
					let src = src_dir.join(&component.path);
					(src.is_dir(), src)
				}
			};
			let dest = match apply_mode.destination_location() {
				ComponentLocation::Storage if is_dir => dir_storage_location(component, dest_dir),
				ComponentLocation::Storage => storage_location(component, dest_dir),
				ComponentLocation::Instance => dest_dir.join(&component.path),
			};
			if dest.exists() {
				return Ok(None);
			}
			let _ = create_leading_dirs_async(&dest).await;
			std::fs::copy(&src, &dest)
				.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
			Ok(None)
		}
	}
}

/// Stores a file or directory in the storage directory, creating a tarball if it's a directory.
/// Returns the hash of the stored file or directory.
async fn store_file(
	component: &TemplateComponent,
	src_dir: &Path,
	storage_dir: &Path,
) -> anyhow::Result<[u8; 32]> {
	let src = src_dir.join(&component.path);
	if !src.exists() {
		bail!("Source file does not exist: {:?}", src);
	}

	let is_dir = src.is_dir();
	let hash = hash_file(&src, is_dir)
		.with_context(|| format!("Failed to hash file or directory at {:?}", src))?;
	let mut stored_component = component.clone();
	stored_component.set_hash_hex(&hash);
	let dest = storage_location(&stored_component, storage_dir);
	let dest_if_dir = dir_storage_location(&stored_component, storage_dir);

	if is_dir {
		if dest_if_dir.exists() {
			return Ok(hash);
		}
		let _ = create_leading_dirs_async(&dest_if_dir).await;
		let mut arc = tar::Builder::new(File::create(&dest_if_dir).with_context(|| {
			format!(
				"Failed to create tarball file for component at {:?}",
				dest_if_dir
			)
		})?);
		arc.append_dir_all(".", &src).with_context(|| {
			format!(
				"Failed to create tarball for component at {:?}",
				dest_if_dir
			)
		})?;
	} else {
		if dest.exists() {
			return Ok(hash);
		}
		let _ = create_leading_dirs_async(&dest).await;
		tokio::fs::copy(&src, &dest)
			.await
			.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
	}

	Ok(hash)
}

async fn restore_file(
	component: &TemplateComponent,
	storage_dir: &Path,
	dest_dir: &Path,
	merge_mode: ComponentMergeMode,
	save_pretemplate: bool,
) -> anyhow::Result<Option<TemplateComponent>> {
	let (is_dir, src) = storage_component_path(component, storage_dir);
	let dest = dest_dir.join(&component.path);

	if check_path(&dest) {
		bail!("Destination path is invalid: {:?}", dest);
	}
	if merge_mode == ComponentMergeMode::Skip && dest.exists() {
		return Ok(Some(TemplateComponent {
			hash: SKIPPED_HASH.to_string(),
			..component.clone()
		}));
	}
	if !is_dir && merge_mode == ComponentMergeMode::MergeUnder && dest.exists() {
		return Ok(Some(TemplateComponent {
			hash: SKIPPED_HASH.to_string(),
			..component.clone()
		}));
	}
	// Save the pretemplate component if it exists
	let pretemplate_component = if save_pretemplate && dest.exists() {
		let hash = store_file(component, dest_dir, storage_dir)
			.await
			.with_context(|| format!("Failed to store pretemplate component at {:?}", dest))?;
		let mut pretemplate_component = component.clone();
		pretemplate_component.set_hash_hex(&hash);
		Some(pretemplate_component)
	} else {
		None
	};

	if is_dir {
		let _ = tokio::fs::create_dir_all(&dest).await;
		extract_dir(&src, &dest, merge_mode)
			.await
			.with_context(|| format!("Failed to extract directory from {:?} to {:?}", src, dest))?;
	} else {
		let _ = create_leading_dirs_async(&dest).await;
		tokio::fs::copy(&src, &dest)
			.await
			.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
	}

	Ok(pretemplate_component)
}

async fn extract_dir(
	src: &Path,
	dest: &Path,
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<()> {
	let tar_file = File::open(src)
		.with_context(|| format!("Failed to open tarball file for component at {:?}", src))?;
	let mut archive = Archive::new(BufReader::new(tar_file));
	if merge_mode == ComponentMergeMode::Replace && dest.exists() {
		tokio::fs::remove_dir_all(dest)
			.await
			.with_context(|| format!("Failed to remove existing directory at {:?}", dest))?;
	}
	tokio::fs::create_dir_all(dest)
		.await
		.with_context(|| format!("Failed to create destination directory at {:?}", dest))?;
	let src = src.to_owned();
	let dest = dest.to_owned();
	tokio::task::spawn_blocking(move || {
		for entry in archive
			.entries()
			.with_context(|| format!("Failed to read directory archive at {:?}", src))?
		{
			let mut entry = entry.with_context(|| {
				format!("Failed to read entry in directory archive at {:?}", src)
			})?;
			let entry_path = entry
				.path()
				.with_context(|| format!("Failed to read entry path in {:?}", src))?
				.into_owned();
			let mut relative = PathBuf::new();
			for part in entry_path.components() {
				match part {
					std::path::Component::CurDir => {}
					std::path::Component::Normal(part) => relative.push(part),
					_ => bail!("Invalid path in directory archive: {:?}", entry_path),
				}
			}
			let target = dest.join(relative);
			if merge_mode == ComponentMergeMode::MergeUnder
				&& entry.header().entry_type().is_file()
				&& target.exists()
			{
				continue;
			}
			if !entry.unpack_in(&dest)? {
				bail!("Invalid path in directory archive: {:?}", entry_path);
			}
		}
		Ok::<_, anyhow::Error>(())
	})
	.await??;

	Ok(())
}

pub async fn remove(
	component: &TemplateComponent,
	pretemplate_component: Option<&TemplateComponent>,
	storage_dir: &Path,
	dest_dir: &Path,
	location: ComponentLocation,
) -> anyhow::Result<()> {
	if component.hash == SKIPPED_HASH {
		return Ok(());
	}

	let (is_dir, dest) = match location {
		ComponentLocation::Storage => storage_component_path(component, dest_dir),
		ComponentLocation::Instance => {
			let dest = dest_dir.join(&component.path);
			(dest.is_dir(), dest)
		}
	};

	let merge_mode = component.merge_mode.unwrap_or(ComponentMergeMode::Skip);

	match location {
		ComponentLocation::Storage => {
			let _ = tokio::fs::remove_file(&dest).await;
		}
		ComponentLocation::Instance => {
			if is_dir {
				remove_directory(
					component,
					pretemplate_component,
					storage_dir,
					&dest,
					merge_mode,
				)
				.await?;
			} else {
				match merge_mode {
					ComponentMergeMode::Skip | ComponentMergeMode::MergeUnder => {
						if let Some(pretemplate_component) = pretemplate_component {
							if pretemplate_component.hash == SKIPPED_HASH {
								// The existing component must be the template one since there wasn't one before
								let _ = tokio::fs::remove_file(&dest).await; // Might need a logic check on this since we don't save the pretemplate component for skip mode above
							}
						} else if component.hash.is_empty() {
							// User-specified remove
							let _ = tokio::fs::remove_file(&dest).await;
						} else {
							bail!(
								"Pretemplate component is missing, not removing to prevent data loss"
							);
						};
					}
					ComponentMergeMode::MergeOver | ComponentMergeMode::Replace => {
						// Only restore the original component if the user hasn't modified the file from the template replacement (there may be data loss otherwise)
						let hash = hash_file(&dest, is_dir).with_context(|| {
							format!("Failed to hash file or directory at {:?}", dest)
						})?;
						if hash.as_slice() == component.get_hash_hex().as_slice() {
							if let Some(pretemplate_component) = pretemplate_component {
								restore_file(
									pretemplate_component,
									storage_dir,
									dest_dir,
									ComponentMergeMode::Replace,
									false,
								)
								.await
								.with_context(|| {
									format!(
										"Failed to restore previous file or directory at {:?}",
										dest
									)
								})?;
							} else {
								let _ = tokio::fs::remove_file(&dest).await;
							}
						}
					}
					_ => {
						bail!("Unsupported merge mode");
					}
				}
			}
		}
	}

	Ok(())
}

/// TODO: Simplify this code
async fn remove_directory(
	component: &TemplateComponent,
	pretemplate_component: Option<&TemplateComponent>,
	storage_dir: &Path,
	dest: &Path,
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<()> {
	if !dest.exists() {
		return Ok(());
	}

	match merge_mode {
		ComponentMergeMode::Skip => {
			if let Some(pretemplate_component) = pretemplate_component {
				if pretemplate_component.hash == SKIPPED_HASH {
					tokio::fs::remove_dir_all(dest).await.with_context(|| {
						format!("Failed to remove skipped directory at {:?}", dest)
					})?;
				}
			} else if component.hash.is_empty() {
				// User-specified remove
				tokio::fs::remove_dir_all(dest).await?;
			} else {
				bail!("Pretemplate component is missing, not removing to prevent data loss");
			}
		}
		ComponentMergeMode::Replace => {
			let expected_hash = component.get_hash_hex();
			let dest_for_hash = dest.to_owned();
			let actual_hash =
				tokio::task::spawn_blocking(move || hash_file(&dest_for_hash, true)).await??;
			if actual_hash.as_slice() != expected_hash.as_slice() {
				return Ok(());
			}

			if let Some(pretemplate) =
				pretemplate_component.filter(|pretemplate| pretemplate.hash != SKIPPED_HASH)
			{
				restore_file(
					pretemplate,
					storage_dir,
					dest.parent().unwrap_or_else(|| Path::new(".")),
					ComponentMergeMode::Replace,
					false,
				)
				.await
				.with_context(|| {
					format!("Failed to restore pretemplate directory at {:?}", dest)
				})?;
			} else {
				tokio::fs::remove_dir_all(dest).await.with_context(|| {
					format!("Failed to remove template directory at {:?}", dest)
				})?;
			}
		}
		ComponentMergeMode::MergeUnder | ComponentMergeMode::MergeOver => {
			let component_archive = dir_storage_location(component, storage_dir);
			let original_archive = pretemplate_component
				.filter(|pretemplate| pretemplate.hash != SKIPPED_HASH)
				.map(|pretemplate| dir_storage_location(pretemplate, storage_dir));
			let dest = dest.to_owned();
			tokio::task::spawn_blocking(move || {
				remove_merged_directory(
					&component_archive,
					original_archive.as_deref(),
					&dest,
					merge_mode,
				)
			})
			.await??;
		}
		ComponentMergeMode::Append | ComponentMergeMode::Prepend => {
			bail!(
				"Unsupported merge mode for file directories: {:?}",
				merge_mode
			);
		}
	}

	Ok(())
}

fn remove_merged_directory(
	template_archive: &Path,
	original_archive: Option<&Path>,
	dest: &Path,
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<()> {
	let original = match original_archive {
		Some(path) => index_directory_archive(path, merge_mode == ComponentMergeMode::MergeOver)?,
		None => DirectoryArchiveIndex::default(),
	};
	let file = File::open(template_archive)
		.with_context(|| format!("Failed to open template archive at {:?}", template_archive))?;
	let mut archive = Archive::new(BufReader::new(file));
	for entry in archive
		.entries()
		.with_context(|| format!("Failed to read template archive at {:?}", template_archive))?
	{
		let mut entry =
			entry.with_context(|| format!("Failed to read entry in {:?}", template_archive))?;
		let entry_path = entry
			.path()
			.with_context(|| format!("Failed to read entry path in {:?}", template_archive))?;
		let mut relative = PathBuf::new();
		for part in entry_path.components() {
			match part {
				std::path::Component::CurDir => {}
				std::path::Component::Normal(part) => relative.push(part),
				_ => bail!("Invalid path in directory archive: {:?}", entry_path),
			}
		}
		if relative.as_os_str().is_empty() || entry.header().entry_type().is_dir() {
			continue;
		}
		if !entry.header().entry_type().is_file() {
			bail!(
				"Unsupported entry type in directory archive: {:?}",
				relative
			);
		}

		let mut template_contents = Vec::new();
		std::io::Read::read_to_end(&mut entry, &mut template_contents)
			.with_context(|| format!("Failed to read archived file {:?}", relative))?;
		if original.directories.contains(&relative) {
			continue;
		}

		let target = dest.join(&relative);
		if !target.exists() || !target.is_file() {
			continue;
		}
		let target_hash = hash_file(&target, false)?;
		if target_hash != *blake3::hash(&template_contents).as_bytes() {
			continue;
		}

		if merge_mode == ComponentMergeMode::MergeOver
			&& let Some(original_contents) = original.files.get(&relative)
		{
			create_leading_dirs(&target)
				.with_context(|| format!("Failed to create parent directories for {:?}", target))?;
			std::fs::write(&target, original_contents)
				.with_context(|| format!("Failed to restore pretemplate file at {:?}", target))?;
		} else if !original.files.contains_key(&relative) {
			if target.exists() {
				std::fs::remove_file(&target)
					.with_context(|| format!("Failed to remove file at {:?}", target))?;
			}
		}
	}

	Ok(())
}

#[derive(Default)]
struct DirectoryArchiveIndex {
	files: std::collections::HashMap<PathBuf, Vec<u8>>,
	directories: std::collections::HashSet<PathBuf>,
}

fn index_directory_archive(
	path: &Path,
	store_file_contents: bool,
) -> anyhow::Result<DirectoryArchiveIndex> {
	let file = File::open(path)
		.with_context(|| format!("Failed to open directory archive at {:?}", path))?;
	let mut archive = Archive::new(BufReader::new(file));
	let mut index = DirectoryArchiveIndex::default();
	for entry in archive
		.entries()
		.with_context(|| format!("Failed to read directory archive at {:?}", path))?
	{
		let mut entry = entry.with_context(|| format!("Failed to read entry in {:?}", path))?;
		let entry_path = entry
			.path()
			.with_context(|| format!("Failed to read entry path in {:?}", path))?;
		let mut relative = PathBuf::new();
		for part in entry_path.components() {
			match part {
				std::path::Component::CurDir => {}
				std::path::Component::Normal(part) => relative.push(part),
				_ => bail!("Invalid path in directory archive: {:?}", entry_path),
			}
		}
		if relative.as_os_str().is_empty() {
			continue;
		}
		if entry.header().entry_type().is_dir() {
			index.directories.insert(relative.clone());
			let mut parent = relative.parent();
			while let Some(path) = parent {
				if path.as_os_str().is_empty() {
					break;
				}
				index.directories.insert(path.to_owned());
				parent = path.parent();
			}
		} else if entry.header().entry_type().is_file() {
			if store_file_contents {
				let mut contents = Vec::new();
				std::io::Read::read_to_end(&mut entry, &mut contents).with_context(|| {
					format!("Failed to read archived file {:?} in {:?}", relative, path)
				})?;
				index.files.insert(relative.clone(), contents);
			} else {
				index.files.insert(relative.clone(), Vec::new());
			}
			let mut parent = relative.parent();
			while let Some(path) = parent {
				if path.as_os_str().is_empty() {
					break;
				}
				index.directories.insert(path.to_owned());
				parent = path.parent();
			}
		} else {
			bail!(
				"Unsupported entry type in directory archive {:?}: {:?}",
				path,
				relative
			);
		}
	}
	Ok(index)
}

pub async fn get_component_contents(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
) -> anyhow::Result<ComponentContents> {
	match location {
		ComponentLocation::Instance => {
			if subpath.is_some_and(|subpath| !subpath.is_empty()) {
				bail!("Subpaths are only supported for stored file components");
			}
			let path = src_dir.join(&component.path);
			if check_path(&path) {
				bail!("Component path is invalid: {:?}", path);
			}
			if path.is_dir() {
				let children = discover_components(&component.path, src_dir)?
					.into_iter()
					.map(|component| component.info)
					.collect();
				Ok(ComponentContents::Explore(children))
			} else {
				let contents = std::fs::read_to_string(&path)
					.with_context(|| format!("Failed to read text component at {:?}", path))?;
				Ok(ComponentContents::Text(contents))
			}
		}
		ComponentLocation::Storage => {
			let subpath = relative_subpath(subpath)?;
			let (is_dir, path) = storage_component_path(component, src_dir);
			if is_dir {
				let index = index_directory_archive(&path, true)?;
				let selected_path = path.join(&subpath);
				let selected = subpath.as_path();
				if subpath.as_os_str().is_empty() || index.directories.contains(selected) {
					Ok(ComponentContents::Explore(archive_children(
						&index, selected,
					)))
				} else {
					let contents = index
						.files
						.get(selected)
						.with_context(|| {
							format!(
								"Stored component subpath {:?} does not exist in {:?}",
								subpath, component.path
							)
						})?
						.clone();
					let contents = String::from_utf8(contents).with_context(|| {
						format!(
							"Stored component at {:?} is not valid UTF-8 text",
							selected_path
						)
					})?;
					Ok(ComponentContents::Text(contents))
				}
			} else {
				let contents = std::fs::read_to_string(&path)
					.with_context(|| format!("Failed to read text component at {:?}", path))?;
				Ok(ComponentContents::Text(contents))
			}
		}
	}
}

pub async fn edit_component(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
	edit: ComponentEdit,
	is_still_used: bool,
) -> anyhow::Result<Option<TemplateComponent>> {
	let contents = match edit {
		ComponentEdit::Text(contents) => Some(contents),
		ComponentEdit::Remove => None,
		ComponentEdit::Control(_) => bail!("File components can only be edited with text edits"),
	};

	match location {
		ComponentLocation::Instance => {
			if subpath.is_some_and(|subpath| !subpath.is_empty()) {
				bail!("Subpaths are only supported for stored file components");
			}
			let path = src_dir.join(&component.path);
			if check_path(&path) {
				bail!("Component path is invalid: {:?}", path);
			}
			if !path.is_file() {
				bail!("File component is not a regular file: {:?}", path);
			}
			if let Some(contents) = contents {
				std::fs::write(&path, &contents)
					.with_context(|| format!("Failed to write text component at {:?}", path))?;
			}
			Ok(None)
		}
		ComponentLocation::Storage => {
			let subpath = relative_subpath(subpath)?;
			let (is_dir, old_path) = storage_component_path(component, src_dir);
			let mut updated = component.clone();
			if is_dir {
				if subpath.as_os_str().is_empty() {
					bail!("A stored directory must be explored to edit one of its files");
				}
				let mut index = index_directory_archive(&old_path, true)?;
				if let Some(contents) = contents {
					let stored_contents = index.files.get_mut(&subpath).with_context(|| {
						format!("Stored component subpath is not a file: {:?}", subpath)
					})?;
					*stored_contents = contents.as_bytes().to_vec();
				} else {
					if !index.files.contains_key(&subpath) && !index.directories.contains(&subpath)
					{
						bail!("Stored component subpath does not exist: {:?}", subpath);
					}
					index.files.retain(|path, _| !path.starts_with(&subpath));
					index.directories.retain(|path| !path.starts_with(&subpath));
				}
				let hash = hash_directory_index(&index)?;
				updated.set_hash_hex(&hash);
				store_directory(&index, &updated, src_dir)?;
			} else {
				if !subpath.as_os_str().is_empty() {
					bail!("Subpaths cannot be used with stored file components");
				}
				let contents = contents.context("Cannot remove a stored file component")?;
				let hash = *blake3::hash(contents.as_bytes()).as_bytes();
				updated.set_hash_hex(&hash);
				store_file_contents(&updated, src_dir, contents.as_bytes())?;
			}

			if !is_still_used && updated.hash != component.hash {
				remove_stored_component(component, src_dir, is_dir)?;
			}
			Ok(Some(updated))
		}
	}
}

fn relative_subpath(subpath: Option<&str>) -> anyhow::Result<PathBuf> {
	let path = PathBuf::from(subpath.unwrap_or_default());
	if path.is_absolute() || check_path(&path) {
		bail!("Invalid stored component subpath: {subpath:?}");
	}
	Ok(path)
}

fn storage_component_path(component: &TemplateComponent, storage_dir: &Path) -> (bool, PathBuf) {
	let file = storage_location(component, storage_dir);
	let directory = dir_storage_location(component, storage_dir);
	if file.exists() || !directory.exists() {
		(false, file)
	} else {
		(true, directory)
	}
}

fn archive_children(index: &DirectoryArchiveIndex, parent: &Path) -> Vec<ComponentInfo> {
	let mut children = BTreeSet::new();
	for directory in &index.directories {
		if directory.parent().unwrap_or_else(|| Path::new("")) == parent {
			children.insert((false, directory.clone()));
		}
	}
	for file in index.files.keys() {
		if file.parent().unwrap_or_else(|| Path::new("")) == parent {
			children.insert((true, file.clone()));
		}
	}

	children
		.into_iter()
		.map(|(is_file, path)| {
			let name = path
				.file_name()
				.unwrap_or_default()
				.to_string_lossy()
				.to_string();
			component_info(
				path.to_string_lossy().to_string(),
				Some(name),
				!is_file,
				None,
			)
		})
		.collect()
}

fn store_file_contents(
	component: &TemplateComponent,
	storage_dir: &Path,
	contents: &[u8],
) -> anyhow::Result<()> {
	let path = storage_location(component, storage_dir);
	if path.exists() {
		return Ok(());
	}
	create_leading_dirs(&path)
		.with_context(|| format!("Failed to create directories for {:?}", path))?;
	std::fs::write(&path, contents)
		.with_context(|| format!("Failed to store edited component at {:?}", path))
}

fn remove_stored_component(
	component: &TemplateComponent,
	storage_dir: &Path,
	is_dir: bool,
) -> anyhow::Result<()> {
	let path = if is_dir {
		dir_storage_location(component, storage_dir)
	} else {
		storage_location(component, storage_dir)
	};
	std::fs::remove_file(&path)
		.with_context(|| format!("Failed to remove stored component at {:?}", path))
}

fn store_directory(
	index: &DirectoryArchiveIndex,
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<()> {
	let path = dir_storage_location(component, storage_dir);
	if path.exists() {
		return Ok(());
	}
	create_leading_dirs(&path)
		.with_context(|| format!("Failed to create directories for {:?}", path))?;
	let file = File::create(&path)
		.with_context(|| format!("Failed to create directory archive at {:?}", path))?;
	let mut archive = tar::Builder::new(file);
	for directory in &index.directories {
		let mut header = tar::Header::new_gnu();
		header.set_entry_type(tar::EntryType::Directory);
		header.set_size(0);
		header.set_mode(0o755);
		header.set_mtime(0);
		header.set_cksum();
		archive
			.append_data(&mut header, directory, std::io::empty())
			.with_context(|| format!("Failed to archive directory {:?}", directory))?;
	}
	for (file_path, contents) in &index.files {
		let mut header = tar::Header::new_gnu();
		header.set_size(contents.len() as u64);
		header.set_mode(0o644);
		header.set_mtime(0);
		header.set_cksum();
		archive
			.append_data(&mut header, file_path, contents.as_slice())
			.with_context(|| format!("Failed to archive file {:?}", file_path))?;
	}
	archive
		.finish()
		.with_context(|| format!("Failed to finish directory archive at {:?}", path))?;
	Ok(())
}

/// Computes the blake3 hash of a file or directory
fn hash_file(path: &Path, is_dir: bool) -> anyhow::Result<[u8; 32]> {
	let mut hasher = blake3::Hasher::new();
	hash(path, &mut hasher, is_dir)
		.with_context(|| format!("Failed to hash file or directory at {:?}", path))?;
	Ok(hasher.finalize().into())
}

fn hash(path: &Path, hasher: &mut blake3::Hasher, is_dir: bool) -> anyhow::Result<()> {
	if is_dir {
		let mut entries = Vec::new();
		for entry in path.read_dir()? {
			let entry = entry?;
			entries.push((entry.path(), entry.file_type()?.is_dir()));
		}
		entries.sort();
		for entry in entries {
			hasher.update(
				entry
					.0
					.strip_prefix(path)
					.unwrap()
					.to_string_lossy()
					.as_bytes(),
			);
			hasher.update(if entry.1 { &[1] } else { &[0] });
			hash(&entry.0, hasher, entry.1)?;
		}
	} else {
		let mut file = File::open(path)?;
		std::io::copy(&mut file, hasher)?;
		// TODO: We need to also include metadata like permissions, (timestamps not needed) in a way that is consistent across platforms
	}
	Ok(())
}

fn hash_directory_index(index: &DirectoryArchiveIndex) -> anyhow::Result<[u8; 32]> {
	let mut hasher = blake3::Hasher::new();
	hash_directory_index_contents(Path::new(""), index, &mut hasher)?;
	Ok(hasher.finalize().into())
}

fn hash_directory_index_contents(
	parent: &Path,
	index: &DirectoryArchiveIndex,
	hasher: &mut blake3::Hasher,
) -> anyhow::Result<()> {
	let mut entries = Vec::new();
	entries.extend(
		index
			.directories
			.iter()
			.filter(|path| path.parent().unwrap_or_else(|| Path::new("")) == parent)
			.map(|path| (path, true)),
	);
	entries.extend(
		index
			.files
			.keys()
			.filter(|path| path.parent().unwrap_or_else(|| Path::new("")) == parent)
			.map(|path| (path, false)),
	);
	entries.sort_by(|left, right| left.0.cmp(right.0));

	for (path, is_dir) in entries {
		let name = path.strip_prefix(parent).unwrap_or(path);
		hasher.update(name.to_string_lossy().as_bytes());
		hasher.update(if is_dir { &[1] } else { &[0] });
		if is_dir {
			hash_directory_index_contents(path, index, hasher)?;
		} else {
			let contents = index
				.files
				.get(path)
				.with_context(|| format!("Missing archived file contents for {:?}", path))?;
			hasher.update(contents);
		}
	}
	Ok(())
}

pub fn discover_components(path: &str, dir: &Path) -> anyhow::Result<Vec<DiscoveredComponent>> {
	let path = if path.is_empty() {
		dir.to_owned()
	} else {
		dir.join(path)
	};
	if !path.exists() || !path.is_dir() {
		return Ok(Vec::new());
	}

	let mut out = Vec::new();
	for entry in path.read_dir()? {
		let Ok(entry) = entry else {
			continue;
		};
		let Ok(file_type) = entry.file_type() else {
			continue;
		};
		let path = entry.path();
		let file_name = path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string();
		let path = path
			.strip_prefix(dir)
			.unwrap_or_else(|_| Path::new(&file_name))
			.to_string_lossy()
			.to_string();
		let has_children = file_type.is_dir();

		let preview = if file_type.is_file() {
			entry
				.metadata()
				.ok()
				.map(|x| MemoryNum::from_bytes(x.len() as usize).nicefy().to_string())
		} else {
			None
		};

		out.push(DiscoveredComponent {
			info: component_info(path, Some(file_name), has_children, preview),
			has_children,
			is_usable: !file_type.is_dir(),
		});
	}

	out.sort_by_key(|x| (!x.has_children, x.info.name.clone()));

	Ok(out)
}

pub fn inspect_component(
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<ComponentInfo> {
	let (is_dir, path) = storage_component_path(component, storage_dir);
	if !path.exists() {
		bail!(
			"Stored file component data was not found for hash {}",
			component.hash
		);
	}
	let preview = if is_dir {
		None
	} else {
		let size = path
			.metadata()
			.with_context(|| format!("Failed to inspect stored file component at {:?}", path))?
			.len() as usize;
		Some(MemoryNum::from_bytes(size).nicefy().to_string())
	};

	Ok(component_info(
		component.path.clone(),
		component.name.clone(),
		is_dir,
		preview,
	))
}

fn component_info(
	path: String,
	name: Option<String>,
	is_dir: bool,
	preview: Option<String>,
) -> ComponentInfo {
	let ext = Path::new(&path)
		.extension()
		.unwrap_or_default()
		.to_string_lossy()
		.to_string();
	let icon = if is_dir {
		NitroIcon::Folder
	} else {
		FILE_ICON_ASSOCIATIONS
			.iter()
			.find(|(extension, _)| extension == &ext)
			.map(|(_, icon)| *icon)
			.unwrap_or(NitroIcon::File)
	};
	let name = name.or_else(|| {
		Path::new(&path)
			.file_name()
			.map(|name| name.to_string_lossy().to_string())
	});

	let edit_mode = if is_dir {
		Some(ComponentEditMode::Explore)
	} else if EDITABLE_FILES.contains(&ext.as_str()) {
		Some(ComponentEditMode::Text)
	} else {
		None
	};

	ComponentInfo {
		path,
		name,
		icon: Some(icon),
		preview,
		edit_mode,
	}
}

fn storage_location(component: &TemplateComponent, storage_dir: &Path) -> PathBuf {
	component
		.storage_path(storage_dir)
		.join(&component.hash[0..2])
		.join(&component.hash)
}

fn dir_storage_location(component: &TemplateComponent, storage_dir: &Path) -> PathBuf {
	component
		.storage_path(storage_dir)
		.join("dir")
		.join(&component.hash[0..2])
		.join(&component.hash)
}
