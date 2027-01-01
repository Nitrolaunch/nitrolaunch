mod apply;
mod file;
mod json;
mod support;

pub use apply::{
	apply_inherited_components, apply_removes_stale_component, apply_updates_component_contents,
	apply_updates_component_merge_mode, apply_updates_component_path, apply_with_existing_lock,
	apply_without_lock,
};
#[cfg(unix)]
pub use file::file_component_discovery_skips_symlinks;
pub use file::{
	directory_component_hash_is_stable, directory_file_blobs_are_shared,
	directory_merge_over_existing, directory_merge_over_missing, directory_merge_under_existing,
	directory_merge_under_missing, directory_replace_existing, directory_replace_missing,
	directory_skip_existing, directory_skip_missing, edit_instance_file_component,
	edit_stored_file_component, edit_stored_file_component_removes_unused_old_hash,
	file_component_hash_is_stable, file_merge_over_existing, file_merge_over_missing,
	file_merge_under_existing, file_merge_under_missing, file_remove_empty_hash,
	file_replace_existing, file_replace_missing, file_skip_existing, file_skip_missing,
	file_transfer_instance, remove_stored_file_component_subpath,
};
pub use json::{
	edit_instance_json_component, edit_stored_json_component,
	edit_stored_json_component_removes_unused_old_hash, json_component_hash_is_stable,
	json_merge_over_existing, json_merge_over_missing,
	json_merge_over_removal_preserves_user_edits, json_merge_under_existing,
	json_merge_under_missing, json_merge_under_removes_missing_nested_selection,
	json_remove_empty_hash, json_replace_existing, json_replace_missing,
	json_replace_removal_preserves_user_edits, json_replace_restores_null_pretemplate,
	json_skip_existing, json_skip_missing, json_transfer_instance,
	remove_stored_json_component_subpath,
};
