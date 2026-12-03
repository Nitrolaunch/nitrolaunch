use std::{fs::File, io::BufReader, path::Path};

use anyhow::{Context, bail};
use nitro_core::io::files::create_leading_dirs_async;
use nitro_instance::template::{
	ComponentApplyMode, ComponentLocation, ComponentMergeMode, TemplateComponent,
};
use nitro_shared::io::check_path;
use tar::Archive;

pub async fn apply_file(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<()> {
	let src = match apply_mode.source_location() {
		ComponentLocation::Storage => component
			.storage_path(src_dir)
			.join(&component.hash[0..2])
			.join(&component.hash),
		ComponentLocation::Instance => src_dir.join(&component.path),
	};
	let dest = match apply_mode.destination_location() {
		ComponentLocation::Storage => component
			.storage_path(dest_dir)
			.join(&component.hash[0..2])
			.join(&component.hash),
		ComponentLocation::Instance => dest_dir.join(&component.path),
	};
	let src_if_dir = component
		.storage_path(src_dir)
		.join("dir")
		.join(&component.hash[0..2])
		.join(&component.hash);
	let dest_if_dir = component
		.storage_path(dest_dir)
		.join("dir")
		.join(&component.hash[0..2])
		.join(&component.hash);

	let is_dir = match apply_mode.source_location() {
		ComponentLocation::Storage => !src.exists() && src_if_dir.exists(),
		ComponentLocation::Instance => src.is_dir(),
	};

	let merge_mode = component.merge_mode.unwrap_or(ComponentMergeMode::Skip);

	match apply_mode {
		ComponentApplyMode::TransferStorage => {
			let src = if is_dir { src_if_dir } else { src };
			let dest = if is_dir { dest_if_dir } else { dest };
			if dest.exists() {
				return Ok(());
			}
			let _ = create_leading_dirs_async(&dest).await;
			std::fs::copy(&src, &dest)
				.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
		}
		ComponentApplyMode::Save => {
			if is_dir {
				let dest = dest_if_dir;
				if dest.exists() {
					return Ok(());
				}
				let _ = create_leading_dirs_async(&dest).await;
				let mut arc = tar::Builder::new(File::create(&dest).with_context(|| {
					format!("Failed to create tarball file for component at {:?}", dest)
				})?);
				arc.append_dir_all(".", &src).with_context(|| {
					format!("Failed to create tarball for component at {:?}", dest)
				})?;
			} else {
				if dest.exists() {
					return Ok(());
				}
				let _ = create_leading_dirs_async(&dest).await;
				tokio::fs::copy(&src, &dest)
					.await
					.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
			}
		}
		ComponentApplyMode::Restore => {
			if !check_path(&dest) {
				bail!("Destination path is invalid: {:?}", dest);
			}
			let src = if is_dir { src_if_dir } else { src };
			if merge_mode != ComponentMergeMode::Replace && dest.exists() {
				return Ok(());
			}
			if is_dir {
				let _ = create_leading_dirs_async(&dest).await;
				let tar_file = File::open(&src).with_context(|| {
					format!("Failed to open tarball file for component at {:?}", src)
				})?;
				let mut archive = Archive::new(BufReader::new(tar_file));
				archive.unpack(&dest).with_context(|| {
					format!("Failed to unpack tarball for component at {:?}", dest)
				})?;
			} else {
				let _ = create_leading_dirs_async(&dest).await;
				tokio::fs::copy(&src, &dest)
					.await
					.with_context(|| format!("Failed to copy file from {:?} to {:?}", src, dest))?;
			}
		}
	}

	Ok(())
}
