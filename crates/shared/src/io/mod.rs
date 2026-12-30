use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};

use crate::{io::config::IO_CONFIG, util::OS_STRING};

/// IO configuration
pub mod config;

/// Create all the directories leading up to a path
pub fn create_leading_dirs(path: &Path) -> std::io::Result<()> {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent)?;
	}

	Ok(())
}

/// Tries to get the user's home dir
pub fn home_dir() -> anyhow::Result<PathBuf> {
	home_dir_from_os(OS_STRING)
}

/// Tries to get the user's home dir from the given OS string
pub fn home_dir_from_os(os: &str) -> anyhow::Result<PathBuf> {
	match os {
		"linux" => Ok(PathBuf::from(std::env::var("HOME")?)),
		"windows" => Ok(PathBuf::from(format!("{}/..", std::env::var("APPDATA")?))),
		"macos" => Ok(PathBuf::from(std::env::var("HOME")?)),
		_ => Ok(PathBuf::from("/")),
	}
}

/// Gets the configured IO link method
pub fn get_link_method() -> LinkMethod {
	let method = IO_CONFIG.get_string("link_method");
	let Some(method) = method else {
		// Hard links require admin privileges on Windows
		#[cfg(target_os = "windows")]
		return LinkMethod::Soft;
		#[cfg(not(target_os = "windows"))]
		return LinkMethod::Hard;
	};

	match method.as_str() {
		"hard" => LinkMethod::Hard,
		"soft" => LinkMethod::Soft,
		"copy" => LinkMethod::Copy,
		_ => LinkMethod::Hard,
	}
}

/// Different methods for files to be linked with
pub enum LinkMethod {
	/// Hardlink
	Hard,
	/// Symlink
	Soft,
	/// File is copied
	Copy,
}

/// Creates a new link if it does not exist
pub fn update_link(path: &Path, link: &Path) -> std::io::Result<()> {
	update_link_with_method(path, link, get_link_method())
}

/// Creates a new link if it does not exist with the given method
pub fn update_link_with_method(
	path: &Path,
	link: &Path,
	method: LinkMethod,
) -> std::io::Result<()> {
	if link.exists() {
		return Ok(());
	}

	match method {
		LinkMethod::Hard => std::fs::hard_link(path, link),
		LinkMethod::Soft =>
		{
			#[allow(deprecated)]
			std::fs::soft_link(path, link)
		}
		LinkMethod::Copy => {
			std::fs::copy(path, link)?;
			Ok(())
		}
	}
}

/// Gets the size of a directory recursively
pub fn dir_size(path: &Path) -> anyhow::Result<usize> {
	if !path.exists() {
		return Ok(0);
	}

	if path.is_file() {
		let meta = path.metadata()?;
		Ok(meta.len() as usize)
	} else {
		let mut sum = 0;
		let read = path.read_dir()?;
		for entry in read {
			let Ok(entry) = entry else {
				continue;
			};

			let Ok(size) = dir_size(&entry.path()) else {
				continue;
			};

			sum += size;
		}

		Ok(sum)
	}
}

/// Checks whether a path contains parent directory references, returning true if it does, false otherwise
pub fn check_path(path: &Path) -> bool {
	path.components()
		.any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Reads a JSON file into a struct. Slower than json_from_file if you have it.
pub fn json_from_file_slow<D: DeserializeOwned>(path: &Path) -> anyhow::Result<D> {
	let file = std::fs::File::open(path)?;
	let reader = std::io::BufReader::new(file);
	serde_json::from_reader(reader).context("Failed to deserialize")
}

/// Writes a struct to a JSON file. Slower than json_to_file if you have it.
pub fn json_to_file_slow<S: Serialize>(path: &Path, data: &S) -> anyhow::Result<()> {
	let file = std::fs::File::create(path)?;
	let writer = std::io::BufWriter::new(file);
	serde_json::to_writer(writer, data).context("Failed to serialize")
}

/// Writes a struct to a JSON file in a pretty-printed format. Slower than json_to_file_pretty if you have it.
pub fn json_to_file_pretty_slow<S: Serialize>(path: &Path, data: &S) -> anyhow::Result<()> {
	let file = std::fs::File::create(path)?;
	let writer = std::io::BufWriter::new(file);
	serde_json::to_writer_pretty(writer, data).context("Failed to serialize")
}
