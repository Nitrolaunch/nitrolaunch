use std::{
	borrow::Cow,
	collections::{BTreeMap, BTreeSet},
	fs::File,
	io::{BufRead, BufReader, BufWriter, Write},
	path::{Path, PathBuf},
	sync::Arc,
};

use anyhow::{Context, bail};
use nitro_core::io::files::create_leading_dirs_async;
use nitro_instance::template::{
	ComponentContents, ComponentEditMode, ComponentInfo, ComponentMergeMode, DiscoveredComponent,
	TemplateComponent,
	format::{ComponentFormatImpl, Subcomponent},
	get_component_storage_path,
};
use nitro_shared::{
	NitroIcon,
	io::{check_path, create_leading_dirs},
	java_args::MemoryNum,
};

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
	Directory(InstanceDirectoryData),
	Index(StoredDirectoryData),
	File(FileData),
}

#[derive(Clone)]
pub struct InstanceDirectoryData {
	path: PathBuf,
	index: Arc<tokio::sync::OnceCell<DirectoryIndex>>,
	hash: Arc<tokio::sync::OnceCell<String>>,
}

#[derive(Clone)]
pub struct StoredDirectoryData {
	storage_dir: PathBuf,
	index: DirectoryIndex,
	pending_files: BTreeMap<PathBuf, Vec<u8>>,
	hash: String,
}

#[derive(Clone)]
pub enum DirectorySource {
	Path(PathBuf),
	Storage(PathBuf),
}

#[derive(Clone)]
pub struct FileData {
	source: PathBuf,
	contents: Option<Vec<u8>>,
	hash: Arc<tokio::sync::OnceCell<String>>,
}

pub struct FileFormat;

#[async_trait::async_trait]
impl ComponentFormatImpl for FileFormat {
	type Data = FileComponentData;

	const DEFAULT_MERGE_MODE: ComponentMergeMode = ComponentMergeMode::Skip;

	fn check_path(&self, path: &str) -> anyhow::Result<()> {
		let path = Path::new(path);
		if path.is_absolute() || check_path(path) {
			bail!("Invalid file component path");
		}
		Ok(())
	}

	async fn hash_data(&mut self, data: &Self::Data) -> anyhow::Result<String> {
		match data {
			FileComponentData::Directory(data) => {
				let hash = data
					.hash
					.get_or_try_init(|| async {
						let index = self.instance_index(data).await?;
						Ok::<_, anyhow::Error>(hex::encode(index.hash()))
					})
					.await?;
				Ok(hash.clone())
			}
			FileComponentData::Index(data) => Ok(data.hash.clone()),
			FileComponentData::File(data) => {
				let hash = data
					.hash
					.get_or_try_init(|| async {
						let path = data.source.clone();
						let hash = tokio::task::spawn_blocking(move || hash_file(&path)).await??;
						Ok::<_, anyhow::Error>(hex::encode(hash))
					})
					.await?;
				Ok(hash.clone())
			}
		}
	}

	async fn read_instance(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>> {
		self.check_path(path)?;
		let path = instance_dir.join(path);
		if !tokio::fs::try_exists(&path).await? {
			return Ok(None);
		}

		let metadata = tokio::fs::metadata(&path).await?;
		if metadata.is_dir() {
			Ok(Some(FileComponentData::Directory(InstanceDirectoryData {
				path,
				index: Arc::new(tokio::sync::OnceCell::new()),
				hash: Arc::new(tokio::sync::OnceCell::new()),
			})))
		} else if metadata.is_file() {
			Ok(Some(FileComponentData::File(FileData {
				source: path,
				contents: None,
				hash: Arc::new(tokio::sync::OnceCell::new()),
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
				create_leading_dirs_async(&destination).await?;
				if let Some(contents) = &data.contents {
					tokio::fs::write(destination, contents).await?;
				} else {
					tokio::fs::copy(&data.source, destination).await?;
				}
			}
			FileComponentData::Directory(data) => {
				let index = self.instance_index(data).await?;
				write_directory_instance(
					index,
					&DirectorySource::Path(data.path.clone()),
					&BTreeMap::new(),
					&destination,
				)
				.await?;
			}
			FileComponentData::Index(data) => {
				write_directory_instance(
					&data.index,
					&DirectorySource::Storage(data.storage_dir.clone()),
					&data.pending_files,
					&destination,
				)
				.await?;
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
				source: file_path,
				contents: None,
				hash: Arc::new(tokio::sync::OnceCell::from(hash.to_owned())),
			})));
		}

		let directory_path = storage_path(hash, storage_dir, true)?;
		if tokio::fs::try_exists(&directory_path).await? {
			let index = tokio::task::spawn_blocking({
				let directory_path = directory_path.clone();
				move || DirectoryIndex::read(&directory_path)
			})
			.await??;
			return Ok(Some(FileComponentData::Index(StoredDirectoryData {
				storage_dir: storage_dir.to_path_buf(),
				index,
				pending_files: BTreeMap::new(),
				hash: hash.to_owned(),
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
		match data {
			FileComponentData::File(data) => {
				let destination = storage_path(hash, storage_dir, false)?;
				if tokio::fs::try_exists(&destination).await? {
					return Ok(());
				}
				create_leading_dirs_async(&destination).await?;
				if let Some(contents) = &data.contents {
					tokio::fs::write(destination, contents).await?;
				} else {
					tokio::fs::copy(&data.source, destination).await?;
				}
			}
			FileComponentData::Directory(data) => {
				let index = self.instance_index(data).await?;
				write_directory_storage(
					index,
					&DirectorySource::Path(data.path.clone()),
					&BTreeMap::new(),
					hash,
					storage_dir,
				)
				.await?;
			}
			FileComponentData::Index(data) => {
				write_directory_storage(
					&data.index,
					&DirectorySource::Storage(data.storage_dir.clone()),
					&data.pending_files,
					hash,
					storage_dir,
				)
				.await?;
			}
		}
		Ok(())
	}

	async fn remove_instance(&mut self, path: &str, instance_dir: &Path) -> anyhow::Result<()> {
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
		let directory_path = storage_path(hash, storage_dir, true)?;
		if tokio::fs::try_exists(&directory_path).await? {
			tokio::fs::remove_file(directory_path).await?;
			return Ok(());
		}

		let file_path = storage_path(hash, storage_dir, false)?;
		if tokio::fs::try_exists(&file_path).await? {
			let hash = hash.to_owned();
			let storage_dir = storage_dir.to_path_buf();
			let is_referenced =
				tokio::task::spawn_blocking(move || is_file_referenced(&hash, &storage_dir))
					.await??;
			if !is_referenced {
				tokio::fs::remove_file(file_path).await?;
			}
		}
		Ok(())
	}

	async fn remove_subpath(&mut self, data: &mut Self::Data, subpath: &str) -> anyhow::Result<()> {
		let FileComponentData::Index(data) = data else {
			bail!("Cannot remove a subpath from a file component");
		};

		let subpath = relative_subpath(Some(subpath))?;
		if subpath.as_os_str().is_empty() {
			bail!("A directory component cannot be removed as a subpath");
		}
		let mut index = data.index.clone();
		if !index.remove_subtree(&subpath) {
			bail!("Component subpath does not exist");
		}

		data.pending_files
			.retain(|path, _| !path.starts_with(&subpath));
		data.hash = hex::encode(index.hash());
		data.index = index;
		Ok(())
	}

	fn to_contents(
		&self,
		data: &Self::Data,
		subpath: &str,
		_full_path: &str,
	) -> anyhow::Result<ComponentContents> {
		match data {
			FileComponentData::File(data) => {
				if !subpath.is_empty() {
					bail!("File components do not have subpaths");
				}
				let contents = load_file_contents(data)?;
				Ok(ComponentContents::Text(String::from_utf8(contents)?))
			}
			FileComponentData::Directory(data) => {
				contents_from_instance_directory(&data.path, subpath)
			}
			FileComponentData::Index(data) => {
				let subpath = relative_subpath(Some(subpath))?;
				let index = &data.index;
				if subpath.as_os_str().is_empty() || index.directories.contains(&subpath) {
					Ok(ComponentContents::Explore(index.children_info(&subpath)))
				} else if let Some(contents) = data.pending_files.get(&subpath) {
					Ok(ComponentContents::Text(String::from_utf8(
						contents.clone(),
					)?))
				} else if let Some(hash) = index.files.get(&subpath) {
					let file_path = storage_path(hash, &data.storage_dir, false)?;
					Ok(ComponentContents::Text(String::from_utf8(std::fs::read(
						file_path,
					)?)?))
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
				data.hash = Arc::new(tokio::sync::OnceCell::from(hex::encode(
					blake3::hash(&contents).as_bytes(),
				)));
				data.contents = Some(contents);
			}
			FileComponentData::Directory(..) => {
				bail!("Instance directories cannot be edited as text");
			}
			FileComponentData::Index(data) => {
				let subpath = relative_subpath(Some(subpath))?;
				if subpath.as_os_str().is_empty() {
					bail!("A directory component cannot be edited as text");
				}
				let mut index = data.index.clone();
				let contents = contents.into_bytes();
				index.set_file_hash(
					subpath.clone(),
					hex::encode(blake3::hash(&contents).as_bytes()),
				)?;
				data.pending_files.insert(subpath, contents);
				data.hash = hex::encode(index.hash());
				data.index = index;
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
		match subcomponent.data.as_deref() {
			Some(FileComponentData::Directory(data)) => {
				self.instance_directory_children(
					data,
					&subcomponent.component.info.path,
					populate_contents,
				)
				.await
			}
			Some(FileComponentData::Index(data)) => self.directory_index_children(
				&data.index,
				&data.storage_dir,
				&data.pending_files,
				&subcomponent.component.info.path,
				populate_contents,
			),
			_ => Ok(Vec::new()),
		}
	}

	async fn discover(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Vec<DiscoveredComponent>> {
		self.check_path(path)?;
		let full_path = instance_dir.join(path);
		let metadata = match tokio::fs::metadata(&full_path).await {
			Ok(metadata) => metadata,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
			Err(error) => return Err(error.into()),
		};
		if !metadata.is_dir() {
			return Ok(Vec::new());
		}
		let data = InstanceDirectoryData {
			path: full_path,
			index: Arc::new(tokio::sync::OnceCell::new()),
			hash: Arc::new(tokio::sync::OnceCell::new()),
		};
		let children = self.instance_directory_children(&data, path, false).await?;
		Ok(children.into_iter().map(|child| child.component).collect())
	}

	async fn exists_in_instance(&self, path: &str, instance_dir: &Path) -> anyhow::Result<bool> {
		self.check_path(path)?;
		let path = instance_dir.join(path);
		Ok(tokio::fs::try_exists(&path).await?)
	}

	fn should_save_pretemplate(&self, merge_mode: ComponentMergeMode, data: &Self::Data) -> bool {
		match data {
			FileComponentData::File(..) => !matches!(
				merge_mode,
				ComponentMergeMode::Skip | ComponentMergeMode::MergeUnder
			),
			FileComponentData::Directory(..) => !matches!(merge_mode, ComponentMergeMode::Skip),
			FileComponentData::Index(..) => !matches!(merge_mode, ComponentMergeMode::Skip),
		}
	}
}

impl FileFormat {
	async fn instance_index<'a>(
		&self,
		data: &'a InstanceDirectoryData,
	) -> anyhow::Result<&'a DirectoryIndex> {
		Ok(data
			.index
			.get_or_try_init(|| async {
				let path = data.path.clone();
				tokio::task::spawn_blocking(move || DirectoryIndex::from_directory(&path)).await?
			})
			.await?)
	}

	async fn instance_directory_children<'c>(
		&self,
		data: &InstanceDirectoryData,
		parent_path: &str,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, FileComponentData>>> {
		let mut entries = tokio::fs::read_dir(&data.path).await?;
		let mut children = Vec::new();
		while let Some(entry) = entries.next_entry().await? {
			let file_type = entry.file_type().await?;
			if file_type.is_symlink() {
				continue;
			}
			let name = entry.file_name().to_string_lossy().into_owned();
			let is_directory = file_type.is_dir();
			let child_path = Path::new(parent_path).join(&name);
			let child_data = if is_directory {
				FileComponentData::Directory(InstanceDirectoryData {
					path: entry.path(),
					index: Arc::new(tokio::sync::OnceCell::new()),
					hash: Arc::new(tokio::sync::OnceCell::new()),
				})
			} else {
				FileComponentData::File(FileData {
					source: entry.path(),
					contents: None,
					hash: Arc::new(tokio::sync::OnceCell::new()),
				})
			};
			children.push(Subcomponent {
				component: discovered_component(&portable_path(&child_path), &name, is_directory),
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

	fn directory_index_children<'c>(
		&self,
		index: &DirectoryIndex,
		storage_dir: &Path,
		pending_files: &BTreeMap<PathBuf, Vec<u8>>,
		parent_path: &str,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, FileComponentData>>> {
		let entries = index.children(Path::new(""));

		let mut children = Vec::with_capacity(entries.len());
		for entry in entries {
			let name = entry
				.file_name()
				.context("Component entry has no name")?
				.to_string_lossy()
				.into_owned();
			let child_path = Path::new(parent_path).join(&entry);
			let child_path_string = portable_path(&child_path);
			let is_directory = index.directories.contains(&entry);
			let child_data = if is_directory {
				let child_index = index.subtree(&entry);
				let child_pending_files = pending_files
					.iter()
					.filter_map(|(path, contents)| {
						path.strip_prefix(&entry)
							.ok()
							.map(|relative| (relative.to_owned(), contents.clone()))
					})
					.collect();
				FileComponentData::Index(StoredDirectoryData {
					storage_dir: storage_dir.to_path_buf(),
					hash: hex::encode(child_index.hash()),
					index: child_index,
					pending_files: child_pending_files,
				})
			} else {
				let hash = index.files.get(&entry).context("Indexed file is missing")?;
				let file_path = storage_path(hash, storage_dir, false)?;
				FileComponentData::File(FileData {
					source: file_path,
					contents: None,
					hash: Arc::new(tokio::sync::OnceCell::from(hash.clone())),
				})
			};

			children.push(Subcomponent {
				component: discovered_component(&child_path_string, &name, is_directory),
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
	if path.is_absolute() || check_path(path) {
		bail!("Invalid component subpath");
	}
	Ok(path.to_owned())
}

fn portable_path(path: &Path) -> String {
	path.components()
		.map(|component| component.as_os_str().to_string_lossy().into_owned())
		.collect::<Vec<_>>()
		.join("/")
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
		description: None,
		icon: Some(icon),
		preview: preview.map(|size| MemoryNum::from_bytes(size).nicefy().to_string()),
		edit_mode,
		side: None,
	}
}

fn discovered_component(path: &str, name: &str, is_directory: bool) -> DiscoveredComponent {
	DiscoveredComponent {
		info: component_info(path, Some(name), is_directory, None),
		has_children: is_directory,
		is_usable: !is_directory,
	}
}

fn contents_from_instance_directory(
	directory: &Path,
	subpath: &str,
) -> anyhow::Result<ComponentContents> {
	let subpath = relative_subpath(Some(subpath))?;
	let path = directory.join(&subpath);
	let metadata = std::fs::symlink_metadata(&path)?;
	if metadata.file_type().is_symlink() {
		bail!("Symbolic links are not valid file components");
	}
	if metadata.is_dir() {
		let mut contents = Vec::new();
		for entry in std::fs::read_dir(&path)? {
			let entry = entry?;
			let file_type = entry.file_type()?;
			if file_type.is_symlink() || (!file_type.is_dir() && !file_type.is_file()) {
				continue;
			}
			let name = entry.file_name().to_string_lossy().into_owned();
			let display_path = subpath.join(&name);
			contents.push((
				file_type.is_dir(),
				name.clone(),
				component_info(
					&portable_path(&display_path),
					Some(&name),
					file_type.is_dir(),
					None,
				),
			));
		}
		contents.sort_by_key(|(is_directory, name, _)| (!*is_directory, name.clone()));
		Ok(ComponentContents::Explore(
			contents.into_iter().map(|(_, _, info)| info).collect(),
		))
	} else if metadata.is_file() {
		Ok(ComponentContents::Text(String::from_utf8(std::fs::read(
			path,
		)?)?))
	} else {
		bail!("Component subpath does not exist")
	}
}

fn load_file_contents(data: &FileData) -> anyhow::Result<Vec<u8>> {
	if let Some(contents) = &data.contents {
		Ok(contents.clone())
	} else {
		std::fs::read(&data.source).context("Failed to read file contents")
	}
}

fn hash_file(path: &Path) -> anyhow::Result<[u8; 32]> {
	let mut hasher = blake3::Hasher::new();
	let mut file = File::open(path)?;
	std::io::copy(&mut file, &mut hasher)?;
	Ok(*hasher.finalize().as_bytes())
}

fn validate_index_path(path: &Path) -> anyhow::Result<()> {
	if check_path(path) {
		bail!("Component paths in directory indexes cannot contain invalid characters");
	}
	let path = path
		.to_str()
		.context("Component paths in directory indexes must be valid UTF-8")?;
	if path.contains([':', '\n', '\r']) {
		bail!("Component paths in directory indexes cannot contain ':', '\\n', or '\\r'");
	}
	Ok(())
}

fn directory_file_path(
	source: &DirectorySource,
	subpath: &Path,
	hash: &str,
) -> anyhow::Result<PathBuf> {
	match source {
		DirectorySource::Path(path) => Ok(path.join(subpath)),
		DirectorySource::Storage(storage_dir) => storage_path(hash, storage_dir, false),
	}
}

async fn write_directory_instance(
	index: &DirectoryIndex,
	source: &DirectorySource,
	pending_files: &BTreeMap<PathBuf, Vec<u8>>,
	destination: &Path,
) -> anyhow::Result<()> {
	index.validate()?;
	tokio::fs::create_dir_all(destination).await?;
	for directory in &index.directories {
		tokio::fs::create_dir_all(destination.join(directory)).await?;
	}
	for (subpath, hash) in &index.files {
		let target = destination.join(subpath);
		create_leading_dirs_async(&target).await?;
		if let Some(contents) = pending_files.get(subpath) {
			tokio::fs::write(target, contents).await?;
			continue;
		}
		let file_source = directory_file_path(source, subpath, hash)?;
		if file_source != target {
			tokio::fs::copy(file_source, target).await?;
		}
	}
	Ok(())
}

async fn write_directory_storage(
	index: &DirectoryIndex,
	source: &DirectorySource,
	pending_files: &BTreeMap<PathBuf, Vec<u8>>,
	hash: &str,
	storage_dir: &Path,
) -> anyhow::Result<()> {
	index.validate()?;
	for (subpath, file_hash) in &index.files {
		let destination = storage_path(file_hash, storage_dir, false)?;
		if tokio::fs::try_exists(&destination).await? {
			continue;
		}
		create_leading_dirs_async(&destination).await?;
		if let Some(contents) = pending_files.get(subpath) {
			tokio::fs::write(destination, contents).await?;
			continue;
		}
		let file_source = directory_file_path(source, subpath, file_hash)?;
		if file_source != destination {
			tokio::fs::copy(file_source, destination).await?;
		}
	}

	let destination = storage_path(hash, storage_dir, true)?;
	if !tokio::fs::try_exists(&destination).await? {
		create_leading_dirs_async(&destination).await?;
		let index = index.clone();
		tokio::task::spawn_blocking(move || index.write(&destination)).await??;
	}
	Ok(())
}

fn is_file_referenced(hash: &str, storage_dir: &Path) -> anyhow::Result<bool> {
	let directory = get_component_storage_path("file", None, storage_dir).join("dir");
	if !directory.exists() {
		return Ok(false);
	}
	for shard in std::fs::read_dir(directory)? {
		let shard = shard?;
		if !shard.file_type()?.is_dir() {
			continue;
		}
		for manifest in std::fs::read_dir(shard.path())? {
			let manifest = manifest?;
			if !manifest.file_type()?.is_file() {
				continue;
			}
			let index = DirectoryIndex::read(&manifest.path())?;
			if index.files.values().any(|file_hash| file_hash == hash) {
				return Ok(true);
			}
		}
	}
	Ok(false)
}

#[derive(Clone, Default)]
struct DirectoryIndex {
	/// Map of directory subpaths to their corresponding hashes
	files: BTreeMap<PathBuf, String>,
	/// Extra empty directories to write
	directories: BTreeSet<PathBuf>,
}

impl DirectoryIndex {
	fn from_directory(path: &Path) -> anyhow::Result<Self> {
		fn add_entries(
			directory: &Path,
			relative: &Path,
			index: &mut DirectoryIndex,
		) -> anyhow::Result<()> {
			let mut entries = std::fs::read_dir(directory)?
				.map(|entry| entry.map_err(anyhow::Error::from))
				.collect::<anyhow::Result<Vec<_>>>()?;
			entries.sort_by_key(|entry| entry.file_name());
			for entry in entries {
				let file_type = entry.file_type()?;
				if file_type.is_symlink() {
					continue;
				}
				let entry_path = entry.path();
				let child = relative.join(entry.file_name());
				if file_type.is_dir() {
					index.directories.insert(child.clone());
					add_entries(&entry_path, &child, index)?;
				} else if file_type.is_file() {
					let hash = hex::encode(hash_file(&entry_path)?);
					index.files.insert(child, hash);
				}
			}
			Ok(())
		}

		let mut index = Self::default();
		add_entries(path, Path::new(""), &mut index)?;
		index.validate()?;
		Ok(index)
	}

	fn read(path: &Path) -> anyhow::Result<Self> {
		let file = File::open(path)?;
		let reader = BufReader::new(file);
		let mut files = BTreeMap::new();
		let mut directories = BTreeSet::new();
		for line in reader.lines() {
			let line = line?;
			if let Some((subpath, hash)) = line.split_once(':') {
				let subpath = PathBuf::from(subpath);
				files.insert(subpath, hash.to_owned());
			} else {
				let directory = PathBuf::from(line);
				directories.insert(directory);
			}
		}
		let index = Self { files, directories };
		index.validate()?;
		Ok(index)
	}

	fn children(&self, parent: &Path) -> BTreeSet<PathBuf> {
		self.directories
			.iter()
			.filter(|path| path.parent() == Some(parent))
			.chain(
				self.files
					.keys()
					.filter(|path| path.parent() == Some(parent)),
			)
			.cloned()
			.collect()
	}

	fn children_info(&self, parent: &Path) -> Vec<ComponentInfo> {
		self.children(parent)
			.into_iter()
			.map(|path| {
				let is_directory = self.directories.contains(&path);
				let name = path
					.file_name()
					.unwrap_or_default()
					.to_string_lossy()
					.into_owned();
				component_info(&portable_path(&path), Some(&name), is_directory, None)
			})
			.collect()
	}

	fn subtree(&self, prefix: &Path) -> Self {
		let mut subtree = Self::default();
		for directory in &self.directories {
			if directory.starts_with(prefix) && directory != prefix {
				if let Ok(relative) = directory.strip_prefix(prefix) {
					subtree.directories.insert(relative.to_owned());
				}
			}
		}
		for (path, hash) in &self.files {
			if path.starts_with(prefix) {
				if let Ok(relative) = path.strip_prefix(prefix) {
					subtree.files.insert(relative.to_owned(), hash.clone());
				}
			}
		}
		subtree
	}

	fn remove_subtree(&mut self, path: &Path) -> bool {
		let exists = self.files.contains_key(path)
			|| self
				.directories
				.iter()
				.any(|directory| directory.starts_with(path));
		if exists {
			self.files.retain(|entry, _| !entry.starts_with(path));
			self.directories
				.retain(|directory| !directory.starts_with(path));
		}
		exists
	}

	fn set_file_hash(&mut self, path: PathBuf, hash: String) -> anyhow::Result<()> {
		if !self.files.contains_key(&path) {
			bail!("Component subpath is not a file");
		}
		self.files.insert(path, hash);
		Ok(())
	}

	fn write(&self, path: &Path) -> anyhow::Result<()> {
		create_leading_dirs(path)?;
		let file = File::create(path)?;
		let mut writer = BufWriter::new(file);
		for directory in &self.directories {
			writeln!(writer, "{}", portable_path(directory))?;
		}
		for (subpath, hash) in &self.files {
			writeln!(writer, "{}:{hash}", portable_path(subpath))?;
		}
		writer.flush()?;
		Ok(())
	}

	fn validate(&self) -> anyhow::Result<()> {
		for directory in &self.directories {
			validate_index_path(directory)?;
			if self.files.contains_key(directory) {
				bail!("Directory path is also listed as a file");
			}
			if let Some(parent) = directory.parent()
				&& !parent.as_os_str().is_empty()
				&& !self.directories.contains(parent)
			{
				bail!("Directory index is missing a parent directory");
			}
		}
		for (path, hash) in &self.files {
			validate_index_path(path)?;
			let decoded_hash = hex::decode(hash).context("Invalid file hash in directory index")?;
			if decoded_hash.len() != 32 || hex::encode(decoded_hash) != *hash {
				bail!("Invalid file hash in directory index");
			}
			if let Some(parent) = path.parent()
				&& !parent.as_os_str().is_empty()
				&& !self.directories.contains(parent)
			{
				bail!("Directory index is missing a parent directory");
			}
		}
		Ok(())
	}

	fn hash(&self) -> [u8; 32] {
		let mut hasher = blake3::Hasher::new();
		for directory in &self.directories {
			hasher.update(b"dir");
			hasher.update(portable_path(directory).as_bytes());
		}
		for (subpath, hash) in &self.files {
			hasher.update(b"file");
			hasher.update(portable_path(subpath).as_bytes());
			hasher.update(hash.as_bytes());
		}
		*hasher.finalize().as_bytes()
	}
}
