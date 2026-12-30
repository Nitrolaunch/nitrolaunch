use std::{
	borrow::Cow,
	collections::{BTreeSet, HashMap, HashSet},
	fs::File,
	io::{BufReader, Read},
	path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use nitro_instance::template::{
	ComponentContents, ComponentEditMode, ComponentInfo, ComponentMergeMode, DiscoveredComponent,
	TemplateComponent,
	format::{ComponentFormatImpl, Subcomponent},
	get_component_storage_path,
};
use nitro_shared::{NitroIcon, io::check_path as is_path_invalid, java_args::MemoryNum};
use tar::{Archive, Builder};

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

#[derive(Clone)]
pub enum FileComponentData {
	Directory(DirectoryData),
	File(FileData),
}

#[derive(Clone)]
pub struct DirectoryData {
	source: DirectorySource,
	index: Option<DirectoryArchiveIndex>,
	hash: String,
	component_path: String,
}

#[derive(Clone)]
pub enum DirectorySource {
	Path(PathBuf),
	Archive { path: PathBuf, prefix: PathBuf },
	Index,
}

#[derive(Clone)]
pub struct FileData {
	source: FileSource,
	contents: Option<Vec<u8>>,
	hash: String,
}

#[derive(Clone)]
pub enum FileSource {
	Path(PathBuf),
	ArchiveEntry { archive: PathBuf, entry: PathBuf },
	Inline,
}

#[derive(Default, Clone)]
pub struct DirectoryArchiveIndex {
	files: HashMap<PathBuf, Vec<u8>>,
	file_hashes: HashMap<PathBuf, [u8; 32]>,
	directories: HashSet<PathBuf>,
}

pub struct FileFormat;

#[async_trait::async_trait]
impl ComponentFormatImpl for FileFormat {
	type Data = FileComponentData;

	const DEFAULT_MERGE_MODE: ComponentMergeMode = ComponentMergeMode::Skip;

	fn check_path(&self, path: &str) -> anyhow::Result<()> {
		let path = Path::new(path);
		if path.is_absolute() || is_path_invalid(path) {
			bail!("Invalid file component path");
		}
		Ok(())
	}

	async fn hash_data(&mut self, data: &Self::Data) -> String {
		match data {
			FileComponentData::Directory(data) => data.hash.clone(),
			FileComponentData::File(data) => data.hash.clone(),
		}
	}

	async fn read_instance(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>> {
		self.check_path(path)?;
		let component_path = path.to_owned();
		let path = instance_dir.join(path);
		if !tokio::fs::try_exists(&path).await? {
			return Ok(None);
		}

		let metadata = tokio::fs::metadata(&path).await?;
		let (is_directory, hash_path) = (metadata.is_dir(), path.clone());
		let hash =
			tokio::task::spawn_blocking(move || hash_file(&hash_path, is_directory)).await??;
		let hash = hex::encode(hash);

		if metadata.is_dir() {
			Ok(Some(FileComponentData::Directory(DirectoryData {
				source: DirectorySource::Path(path.clone()),
				index: None,
				hash,
				component_path,
			})))
		} else if metadata.is_file() {
			Ok(Some(FileComponentData::File(FileData {
				source: FileSource::Path(path),
				contents: None,
				hash,
			})))
		} else {
			Ok(None)
		}
	}

	async fn write_instance(
		&mut self,
		path: &str,
		data: &Self::Data,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(path)?;
		let destination = instance_dir.join(path);
		match data {
			FileComponentData::File(data) => {
				create_parent_directory_async(&destination).await?;
				if let Some(contents) = &data.contents {
					tokio::fs::write(destination, contents).await?;
				} else {
					match &data.source {
						FileSource::Path(source) => {
							tokio::fs::copy(source, destination).await?;
						}
						FileSource::ArchiveEntry { archive, entry } => {
							let archive = archive.clone();
							let entry = entry.clone();
							tokio::task::spawn_blocking(move || {
								copy_archive_entry(&archive, &entry, &destination)
							})
							.await??;
						}
						FileSource::Inline => bail!("Inline file data has no contents"),
					}
				}
			}
			FileComponentData::Directory(data) => {
				let index = self.load_directory_index(data)?;
				let destination_clone = destination.clone();
				tokio::task::spawn_blocking(move || {
					write_directory_index(&destination_clone, &index)
				})
				.await??;
			}
		}
		Ok(())
	}

	async fn read_storage(
		&self,
		hash: &str,
		storage_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>> {
		let file_path = storage_path(hash, storage_dir, false)?;
		if tokio::fs::try_exists(&file_path).await? {
			return Ok(Some(FileComponentData::File(FileData {
				source: FileSource::Path(file_path),
				contents: None,
				hash: hash.to_owned(),
			})));
		}

		let directory_path = storage_path(hash, storage_dir, true)?;
		if tokio::fs::try_exists(&directory_path).await? {
			return Ok(Some(FileComponentData::Directory(DirectoryData {
				source: DirectorySource::Archive {
					path: directory_path,
					prefix: PathBuf::new(),
				},
				index: None,
				hash: hash.to_owned(),
				component_path: String::new(),
			})));
		}
		Ok(None)
	}

	async fn write_storage(
		&mut self,
		hash: &str,
		data: &Self::Data,
		storage_dir: &Path,
	) -> anyhow::Result<()> {
		let is_directory = matches!(data, FileComponentData::Directory(_));
		let destination = storage_path(hash, storage_dir, is_directory)?;
		if tokio::fs::try_exists(&destination).await? {
			return Ok(());
		}
		create_parent_directory_async(&destination).await?;

		match data {
			FileComponentData::File(data) => {
				if let Some(contents) = &data.contents {
					tokio::fs::write(destination, contents).await?;
				} else {
					match &data.source {
						FileSource::Path(source) => {
							tokio::fs::copy(source, destination).await?;
						}
						FileSource::ArchiveEntry { archive, entry } => {
							let archive = archive.clone();
							let entry = entry.clone();
							tokio::task::spawn_blocking(move || {
								copy_archive_entry(&archive, &entry, &destination)
							})
							.await??;
						}
						FileSource::Inline => bail!("Inline file data has no contents"),
					}
				}
			}
			FileComponentData::Directory(data) => {
				if let Some(index) = &data.index {
					let index = index.clone();
					tokio::task::spawn_blocking(move || store_directory(&index, &destination))
						.await??;
				} else {
					match &data.source {
						DirectorySource::Path(source) => {
							let source = source.clone();
							tokio::task::spawn_blocking(move || {
								let file = File::create(&destination)?;
								let mut archive = Builder::new(file);
								archive.append_dir_all(".", source)?;
								archive.finish()?;
								Ok::<_, anyhow::Error>(())
							})
							.await??;
						}
						DirectorySource::Archive { path, prefix }
							if prefix.as_os_str().is_empty() =>
						{
							tokio::fs::copy(path, destination).await?;
						}
						DirectorySource::Archive { .. } | DirectorySource::Index => {
							let index = self.load_directory_index(data)?;
							tokio::task::spawn_blocking(move || {
								store_directory(&index, &destination)
							})
							.await??;
						}
					}
				}
			}
		}
		Ok(())
	}

	async fn remove_instance(
		&mut self,
		path: &str,
		_hash: Option<&str>,
		_merge_mode: ComponentMergeMode,
		_pretemplate_component: Option<&TemplateComponent>,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(path)?;
		let path = instance_dir.join(path);
		if !tokio::fs::try_exists(&path).await? {
			return Ok(());
		}
		if tokio::fs::metadata(&path).await?.is_dir() {
			tokio::fs::remove_dir_all(path).await?;
		} else {
			tokio::fs::remove_file(path).await?;
		}
		Ok(())
	}

	async fn remove_storage(&mut self, hash: &str, storage_dir: &Path) -> anyhow::Result<()> {
		for is_directory in [false, true] {
			let path = storage_path(hash, storage_dir, is_directory)?;
			if tokio::fs::try_exists(&path).await? {
				tokio::fs::remove_file(path).await?;
			}
		}
		Ok(())
	}

	async fn remove_subpath(&mut self, data: &mut Self::Data, subpath: &str) -> anyhow::Result<()> {
		let FileComponentData::Directory(data) = data else {
			bail!("Cannot remove a subpath from a file component");
		};
		if matches!(data.source, DirectorySource::Path(_)) {
			bail!("Cannot remove a subpath from an instance directory");
		}

		let subpath = relative_subpath(Some(subpath))?;
		if subpath.as_os_str().is_empty() {
			bail!("A directory component cannot be removed as a subpath");
		}
		let mut index = self.load_directory_index(data)?;
		let exists = index.files.contains_key(&subpath)
			|| index
				.directories
				.iter()
				.any(|path| path.starts_with(&subpath));
		if !exists {
			bail!("Component subpath does not exist");
		}

		index.files.retain(|path, _| !path.starts_with(&subpath));
		index
			.file_hashes
			.retain(|path, _| !path.starts_with(&subpath));
		index.directories.retain(|path| !path.starts_with(&subpath));
		data.hash = hex::encode(hash_directory_index(&index)?);
		data.index = Some(index);
		data.source = DirectorySource::Index;
		Ok(())
	}

	fn to_contents(&self, data: &Self::Data, subpath: &str) -> anyhow::Result<ComponentContents> {
		match data {
			FileComponentData::File(data) => {
				if !subpath.is_empty() {
					bail!("File components do not have subpaths");
				}
				let contents = load_file_contents(data)?;
				Ok(ComponentContents::Text(String::from_utf8(contents)?))
			}
			FileComponentData::Directory(data) => {
				let subpath = relative_subpath(Some(subpath))?;
				if matches!(data.source, DirectorySource::Path(_)) && data.index.is_none() {
					if !subpath.as_os_str().is_empty() {
						bail!("Instance directory subpaths are not supported");
					}
					let children = self.directory_children(data, &data.component_path, false)?;
					return Ok(ComponentContents::Explore(
						children
							.into_iter()
							.map(|child| child.component.info)
							.collect(),
					));
				}

				let index = self.load_directory_index(data)?;
				if subpath.as_os_str().is_empty() || index.directories.contains(&subpath) {
					Ok(ComponentContents::Explore(archive_children(
						&index, &subpath,
					)))
				} else if let Some(contents) = index.files.get(&subpath) {
					Ok(ComponentContents::Text(String::from_utf8(
						contents.clone(),
					)?))
				} else {
					bail!("Component subpath does not exist")
				}
			}
		}
	}

	async fn edit_subpath_text(
		&mut self,
		data: &mut Self::Data,
		subpath: &str,
		contents: String,
	) -> anyhow::Result<()> {
		match data {
			FileComponentData::File(data) => {
				if !subpath.is_empty() {
					bail!("File components do not have subpaths");
				}
				let contents = contents.into_bytes();
				data.hash = hex::encode(blake3::hash(&contents).as_bytes());
				data.contents = Some(contents);
			}
			FileComponentData::Directory(data) => {
				if matches!(data.source, DirectorySource::Path(_)) {
					bail!("Instance directories cannot be edited as text");
				}
				let subpath = relative_subpath(Some(subpath))?;
				if subpath.as_os_str().is_empty() {
					bail!("A directory component cannot be edited as text");
				}
				let mut index = self.load_directory_index(data)?;
				let contents = contents.into_bytes();
				let file = index
					.files
					.get_mut(&subpath)
					.context("Component subpath is not a file")?;
				*file = contents.clone();
				index
					.file_hashes
					.insert(subpath, *blake3::hash(&contents).as_bytes());
				data.hash = hex::encode(hash_directory_index(&index)?);
				data.index = Some(index);
				data.source = DirectorySource::Index;
			}
		}
		Ok(())
	}

	async fn edit_subpath_control(
		&mut self,
		_data: &mut Self::Data,
		_subpath: &str,
		_edit: serde_json::Value,
	) -> anyhow::Result<()> {
		bail!("Control edits are not supported for file components")
	}

	async fn explore<'c>(
		&self,
		subcomponent: &'c Subcomponent<'c, Self::Data>,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, Self::Data>>> {
		let Some(FileComponentData::Directory(data)) = subcomponent.data.as_deref() else {
			return Ok(Vec::new());
		};
		self.directory_children(data, &subcomponent.component.info.path, populate_contents)
	}

	fn should_save_pretemplate(&self, merge_mode: ComponentMergeMode, data: &Self::Data) -> bool {
		match data {
			FileComponentData::File(..) => !matches!(
				merge_mode,
				ComponentMergeMode::Skip | ComponentMergeMode::MergeUnder
			),
			FileComponentData::Directory(..) => !matches!(merge_mode, ComponentMergeMode::Skip),
		}
	}
}

impl FileFormat {
	fn load_directory_index(&self, data: &DirectoryData) -> anyhow::Result<DirectoryArchiveIndex> {
		if let Some(index) = &data.index {
			return Ok(index.clone());
		}
		match &data.source {
			DirectorySource::Path(path) => index_directory_path(path),
			DirectorySource::Archive { path, prefix } => {
				let index = index_directory_archive(path, true)?;
				Ok(directory_index_subtree(&index, prefix))
			}
			DirectorySource::Index => bail!("Directory index is missing"),
		}
	}

	fn directory_children<'c>(
		&self,
		data: &DirectoryData,
		parent_path: &str,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, FileComponentData>>> {
		if let Some(index) = &data.index {
			return self.directory_index_children(
				index,
				Path::new(""),
				None,
				Some(index),
				parent_path,
				populate_contents,
			);
		}

		match &data.source {
			DirectorySource::Path(path) => {
				let mut entries = std::fs::read_dir(path)?
					.map(|entry| entry.map_err(anyhow::Error::from))
					.collect::<anyhow::Result<Vec<_>>>()?;
				entries.sort_by_key(|entry| entry.file_name());

				let mut children = Vec::with_capacity(entries.len());
				for entry in entries {
					let path = entry.path();
					let metadata = entry.metadata()?;
					let is_directory = metadata.is_dir();
					let name = entry.file_name().to_string_lossy().into_owned();
					let child_path = Path::new(parent_path).join(&name);
					let child_path_string = child_path.to_string_lossy().into_owned();
					let has_children = if is_directory {
						std::fs::read_dir(&path)?.next().transpose()?.is_some()
					} else {
						false
					};
					let hash = hex::encode(hash_file(&path, is_directory)?);
					let child_data = if is_directory {
						FileComponentData::Directory(DirectoryData {
							source: DirectorySource::Path(path),
							index: None,
							hash,
							component_path: child_path_string.clone(),
						})
					} else {
						FileComponentData::File(FileData {
							source: FileSource::Path(path),
							contents: None,
							hash,
						})
					};
					children.push(Subcomponent {
						component: DiscoveredComponent {
							info: component_info(
								&child_path_string,
								Some(&name),
								is_directory,
								(!is_directory).then_some(metadata.len() as usize),
							),
							has_children,
							is_usable: !is_directory,
						},
						data: populate_contents.then_some(Cow::Owned(child_data)),
					});
				}
				children.sort_by_key(|child| {
					(
						!child.component.has_children,
						child.component.info.name.clone(),
					)
				});
				Ok(children)
			}
			DirectorySource::Archive { path, prefix } => {
				let index = index_directory_archive(path, false)?;
				self.directory_index_children(
					&index,
					prefix,
					Some(path),
					Some(&index),
					parent_path,
					populate_contents,
				)
			}
			DirectorySource::Index => bail!("Directory index is missing"),
		}
	}

	fn directory_index_children<'c>(
		&self,
		index: &DirectoryArchiveIndex,
		prefix: &Path,
		archive: Option<&Path>,
		hash_index: Option<&DirectoryArchiveIndex>,
		parent_path: &str,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, FileComponentData>>> {
		let mut entries = BTreeSet::new();
		entries.extend(
			index
				.directories
				.iter()
				.filter(|path| path.parent() == Some(prefix))
				.cloned(),
		);
		entries.extend(
			index
				.files
				.keys()
				.filter(|path| path.parent() == Some(prefix))
				.cloned(),
		);

		let mut children = Vec::with_capacity(entries.len());
		for entry in entries {
			let suffix = if prefix.as_os_str().is_empty() {
				entry.as_path()
			} else {
				entry.strip_prefix(prefix)?
			};
			let name = entry
				.file_name()
				.context("Component entry has no name")?
				.to_string_lossy()
				.into_owned();
			let child_path = Path::new(parent_path).join(suffix);
			let child_path_string = child_path.to_string_lossy().into_owned();
			let is_directory = index.directories.contains(&entry);
			let has_children = is_directory
				&& (index
					.directories
					.iter()
					.any(|path| path.parent() == Some(entry.as_path()))
					|| index
						.files
						.keys()
						.any(|path| path.parent() == Some(entry.as_path())));

			let child_data = if is_directory {
				let child_hash = hash_directory_index_at(
					hash_index.context("Directory archive contents are unavailable")?,
					&entry,
				)?;
				if archive.is_some() {
					FileComponentData::Directory(DirectoryData {
						source: DirectorySource::Archive {
							path: archive.unwrap().to_path_buf(),
							prefix: entry.clone(),
						},
						index: None,
						hash: hex::encode(child_hash),
						component_path: child_path_string.clone(),
					})
				} else {
					FileComponentData::Directory(DirectoryData {
						source: DirectorySource::Index,
						index: Some(directory_index_subtree(index, &entry)),
						hash: hex::encode(child_hash),
						component_path: child_path_string.clone(),
					})
				}
			} else {
				let contents = index.files.get(&entry).context("Indexed file is missing")?;
				let hash = index
					.file_hashes
					.get(&entry)
					.copied()
					.unwrap_or_else(|| *blake3::hash(contents).as_bytes());
				let (source, contents) = if let Some(archive) = archive {
					(
						FileSource::ArchiveEntry {
							archive: archive.to_path_buf(),
							entry: entry.clone(),
						},
						None,
					)
				} else {
					(FileSource::Inline, Some(contents.clone()))
				};
				FileComponentData::File(FileData {
					source,
					contents,
					hash: hex::encode(hash),
				})
			};

			children.push(Subcomponent {
				component: DiscoveredComponent {
					info: component_info(&child_path_string, Some(&name), is_directory, None),
					has_children,
					is_usable: !is_directory,
				},
				data: populate_contents.then_some(Cow::Owned(child_data)),
			});
		}

		children.sort_by_key(|child| {
			(
				!child.component.has_children,
				child.component.info.name.clone(),
			)
		});
		Ok(children)
	}
}

pub fn inspect_component(
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<ComponentInfo> {
	let (is_directory, path) = storage_component_path(component, storage_dir)?;
	if !path.exists() {
		bail!("Component does not exist");
	}
	let preview = if is_directory {
		None
	} else {
		Some(std::fs::metadata(path)?.len() as usize)
	};
	Ok(component_info(
		&component.path,
		Some(
			Path::new(&component.path)
				.file_name()
				.context("Component path has no name")?
				.to_string_lossy()
				.as_ref(),
		),
		is_directory,
		preview,
	))
}

fn create_parent_directory(path: &Path) -> anyhow::Result<()> {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent)?;
	}
	Ok(())
}

async fn create_parent_directory_async(path: &Path) -> anyhow::Result<()> {
	if let Some(parent) = path.parent() {
		tokio::fs::create_dir_all(parent).await?;
	}
	Ok(())
}

fn storage_path(hash: &str, storage_dir: &Path, is_directory: bool) -> anyhow::Result<PathBuf> {
	let shard = hash
		.get(..2)
		.context("Component hash must contain at least two bytes")?;
	let base = get_component_storage_path("file", None, storage_dir);
	Ok(if is_directory {
		base.join("dir").join(shard).join(hash)
	} else {
		base.join(shard).join(hash)
	})
}

fn storage_component_path(
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<(bool, PathBuf)> {
	let file_path = storage_path(&component.hash, storage_dir, false)?;
	if file_path.exists() {
		return Ok((false, file_path));
	}
	Ok((true, storage_path(&component.hash, storage_dir, true)?))
}

fn relative_subpath(subpath: Option<&str>) -> anyhow::Result<PathBuf> {
	let path = Path::new(subpath.unwrap_or_default());
	if path.is_absolute() || is_path_invalid(path) {
		bail!("Invalid component subpath");
	}
	Ok(path.to_owned())
}

fn component_info(
	path: &str,
	name: Option<&str>,
	is_directory: bool,
	preview: Option<usize>,
) -> ComponentInfo {
	let extension = Path::new(path)
		.extension()
		.unwrap_or_default()
		.to_str()
		.unwrap_or_default();
	let icon = if is_directory {
		NitroIcon::Folder
	} else {
		FILE_ICON_ASSOCIATIONS
			.iter()
			.find(|(ext, _)| ext == &extension)
			.map(|(_, icon)| *icon)
			.unwrap_or(NitroIcon::File)
	};
	let name = name.map(str::to_owned).or_else(|| {
		Path::new(path)
			.file_name()
			.map(|name| name.to_string_lossy().into_owned())
	});
	let edit_mode = if is_directory {
		Some(ComponentEditMode::Explore)
	} else if EDITABLE_FILES.contains(&extension) {
		Some(ComponentEditMode::Text)
	} else {
		None
	};

	ComponentInfo {
		path: path.to_owned(),
		name,
		icon: Some(icon),
		preview: preview.map(|size| MemoryNum::from_bytes(size).nicefy().to_string()),
		edit_mode,
	}
}

fn archive_children(index: &DirectoryArchiveIndex, parent: &Path) -> Vec<ComponentInfo> {
	let mut children = BTreeSet::new();
	children.extend(
		index
			.directories
			.iter()
			.filter(|path| path.parent() == Some(parent))
			.cloned(),
	);
	children.extend(
		index
			.files
			.keys()
			.filter(|path| path.parent() == Some(parent))
			.cloned(),
	);
	let mut components = Vec::new();
	for path in children {
		let is_directory = index.directories.contains(&path);
		let name = path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.into_owned();
		components.push(component_info(
			&path.to_string_lossy(),
			Some(&name),
			is_directory,
			None,
		));
	}
	components
}

fn normalize_archive_path(path: &Path) -> anyhow::Result<PathBuf> {
	let mut result = PathBuf::new();
	for component in path.components() {
		match component {
			std::path::Component::Normal(part) => result.push(part),
			std::path::Component::CurDir => {}
			_ => bail!("Invalid path in component archive"),
		}
	}
	Ok(result)
}

fn index_directory_archive(
	path: &Path,
	store_file_contents: bool,
) -> anyhow::Result<DirectoryArchiveIndex> {
	let file = File::open(path)?;
	let mut archive = Archive::new(BufReader::new(file));
	let mut index = DirectoryArchiveIndex::default();

	for entry in archive.entries()? {
		let mut entry = entry?;
		let relative = normalize_archive_path(&entry.path()?)?;
		if relative.as_os_str().is_empty() {
			continue;
		}
		let entry_type = entry.header().entry_type();
		if entry_type.is_dir() {
			index.directories.insert(relative.clone());
		} else if entry_type.is_file() {
			let file_hash = if store_file_contents {
				let mut contents = Vec::new();
				entry.read_to_end(&mut contents)?;
				let hash = *blake3::hash(&contents).as_bytes();
				index.files.insert(relative.clone(), contents);
				hash
			} else {
				let mut hasher = blake3::Hasher::new();
				std::io::copy(&mut entry, &mut hasher)?;
				index.files.insert(relative.clone(), Vec::new());
				*hasher.finalize().as_bytes()
			};
			index.file_hashes.insert(relative.clone(), file_hash);
			let mut parent = relative.parent();
			while let Some(path) = parent {
				if path.as_os_str().is_empty() {
					break;
				}
				index.directories.insert(path.to_owned());
				parent = path.parent();
			}
		}
	}
	Ok(index)
}

fn index_directory_path(path: &Path) -> anyhow::Result<DirectoryArchiveIndex> {
	fn add_entries(
		directory: &Path,
		relative: &Path,
		index: &mut DirectoryArchiveIndex,
	) -> anyhow::Result<()> {
		let mut entries = std::fs::read_dir(directory)?
			.map(|entry| entry.map_err(anyhow::Error::from))
			.collect::<anyhow::Result<Vec<_>>>()?;
		entries.sort_by_key(|entry| entry.file_name());
		for entry in entries {
			let entry_path = entry.path();
			let child = relative.join(entry.file_name());
			let metadata = entry.metadata()?;
			if metadata.is_dir() {
				index.directories.insert(child.clone());
				add_entries(&entry_path, &child, index)?;
			} else if metadata.is_file() {
				let contents = std::fs::read(entry_path)?;
				index
					.file_hashes
					.insert(child.clone(), *blake3::hash(&contents).as_bytes());
				index.files.insert(child, contents);
			}
		}
		Ok(())
	}

	let mut index = DirectoryArchiveIndex::default();
	add_entries(path, Path::new(""), &mut index)?;
	Ok(index)
}

fn directory_index_subtree(index: &DirectoryArchiveIndex, prefix: &Path) -> DirectoryArchiveIndex {
	if prefix.as_os_str().is_empty() {
		return index.clone();
	}
	let mut result = DirectoryArchiveIndex::default();
	for directory in &index.directories {
		if directory.starts_with(prefix) && directory != prefix {
			if let Ok(relative) = directory.strip_prefix(prefix) {
				result.directories.insert(relative.to_owned());
			}
		}
	}
	for (path, contents) in &index.files {
		if path.starts_with(prefix) {
			if let Ok(relative) = path.strip_prefix(prefix) {
				result.files.insert(relative.to_owned(), contents.clone());
				if let Some(hash) = index.file_hashes.get(path) {
					result.file_hashes.insert(relative.to_owned(), *hash);
				}
			}
		}
	}
	result
}

fn hash_file(path: &Path, is_directory: bool) -> anyhow::Result<[u8; 32]> {
	let mut hasher = blake3::Hasher::new();
	if is_directory {
		let mut entries = std::fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
		entries.sort_by_key(|entry| entry.file_name());
		for entry in entries {
			hasher.update(entry.file_name().to_string_lossy().as_bytes());
			if entry.file_type()?.is_dir() {
				hasher.update(b"dir");
				hasher.update(&hash_file(&entry.path(), true)?);
			} else {
				hasher.update(b"file");
				hasher.update(&hash_file(&entry.path(), false)?);
			}
		}
	} else {
		let mut file = File::open(path)?;
		std::io::copy(&mut file, &mut hasher)?;
	}
	Ok(*hasher.finalize().as_bytes())
}

fn hash_directory_index(index: &DirectoryArchiveIndex) -> anyhow::Result<[u8; 32]> {
	hash_directory_index_at(index, Path::new(""))
}

fn hash_directory_index_at(
	index: &DirectoryArchiveIndex,
	parent: &Path,
) -> anyhow::Result<[u8; 32]> {
	let mut hasher = blake3::Hasher::new();
	hash_directory_index_contents(parent, index, &mut hasher)?;
	Ok(*hasher.finalize().as_bytes())
}

fn hash_directory_index_contents(
	parent: &Path,
	index: &DirectoryArchiveIndex,
	hasher: &mut blake3::Hasher,
) -> anyhow::Result<()> {
	let mut entries = BTreeSet::new();
	entries.extend(
		index
			.directories
			.iter()
			.filter(|path| path.parent() == Some(parent))
			.cloned(),
	);
	entries.extend(
		index
			.files
			.keys()
			.filter(|path| path.parent() == Some(parent))
			.cloned(),
	);

	for path in entries {
		let name = path.strip_prefix(parent).unwrap_or(&path);
		hasher.update(name.to_string_lossy().as_bytes());
		if index.directories.contains(&path) {
			hasher.update(b"dir");
			hasher.update(&hash_directory_index_at(index, &path)?);
		} else {
			hasher.update(b"file");
			let hash = index
				.file_hashes
				.get(&path)
				.copied()
				.or_else(|| {
					index
						.files
						.get(&path)
						.map(|contents| *blake3::hash(contents).as_bytes())
				})
				.context("Indexed file hash is missing")?;
			hasher.update(&hash);
		}
	}
	Ok(())
}

fn store_directory(index: &DirectoryArchiveIndex, path: &Path) -> anyhow::Result<()> {
	create_parent_directory(path)?;
	let file = File::create(path)?;
	let mut archive = Builder::new(file);

	let mut directories = index.directories.iter().collect::<Vec<_>>();
	directories.sort();
	for directory in directories {
		validate_relative_path(directory)?;
		let mut header = tar::Header::new_gnu();
		header.set_entry_type(tar::EntryType::Directory);
		header.set_size(0);
		header.set_mode(0o755);
		header.set_mtime(0);
		header.set_cksum();
		archive.append_data(&mut header, directory, std::io::empty())?;
	}

	let mut files = index.files.iter().collect::<Vec<_>>();
	files.sort_by_key(|(path, _)| *path);
	for (file_path, contents) in files {
		validate_relative_path(file_path)?;
		let mut header = tar::Header::new_gnu();
		header.set_entry_type(tar::EntryType::Regular);
		header.set_size(contents.len() as u64);
		header.set_mode(0o644);
		header.set_mtime(0);
		header.set_cksum();
		archive.append_data(&mut header, file_path, contents.as_slice())?;
	}
	archive.finish()?;
	Ok(())
}

fn write_directory_index(destination: &Path, index: &DirectoryArchiveIndex) -> anyhow::Result<()> {
	std::fs::create_dir_all(destination)?;
	let mut directories = index.directories.iter().collect::<Vec<_>>();
	directories.sort();
	for directory in directories {
		validate_relative_path(directory)?;
		std::fs::create_dir_all(destination.join(directory))?;
	}
	for (path, contents) in &index.files {
		validate_relative_path(path)?;
		let target = destination.join(path);
		create_parent_directory(&target)?;
		std::fs::write(target, contents)?;
	}
	Ok(())
}

fn validate_relative_path(path: &Path) -> anyhow::Result<()> {
	if path.is_absolute()
		|| path
			.components()
			.any(|component| !matches!(component, std::path::Component::Normal(_)))
	{
		bail!("Invalid path in component data");
	}
	Ok(())
}

fn load_file_contents(data: &FileData) -> anyhow::Result<Vec<u8>> {
	if let Some(contents) = &data.contents {
		return Ok(contents.clone());
	}
	match &data.source {
		FileSource::Path(path) => Ok(std::fs::read(path)?),
		FileSource::ArchiveEntry { archive, entry } => read_archive_entry(archive, entry),
		FileSource::Inline => bail!("Inline file data has no contents"),
	}
}

fn read_archive_entry(archive_path: &Path, path: &Path) -> anyhow::Result<Vec<u8>> {
	let file = File::open(archive_path)?;
	let mut archive = Archive::new(BufReader::new(file));
	for entry in archive.entries()? {
		let mut entry = entry?;
		if normalize_archive_path(&entry.path()?)? == path {
			let mut contents = Vec::new();
			entry.read_to_end(&mut contents)?;
			return Ok(contents);
		}
	}
	bail!("File is missing from component archive")
}

fn copy_archive_entry(archive_path: &Path, path: &Path, destination: &Path) -> anyhow::Result<()> {
	let file = File::open(archive_path)?;
	let mut archive = Archive::new(BufReader::new(file));
	for entry in archive.entries()? {
		let mut entry = entry?;
		if normalize_archive_path(&entry.path()?)? == path {
			let mut destination = File::create(destination)?;
			std::io::copy(&mut entry, &mut destination)?;
			return Ok(());
		}
	}
	bail!("File is missing from component archive")
}
