use std::{process::ExitCode, sync::atomic::AtomicUsize};

use nitrolaunch::{
	config::Config,
	core::auth_crate::mc::ClientId,
	io::paths::Paths,
	plugin::PluginManager,
	shared::output::{MessageLevel, NitroOutput, Simple},
};

mod general;
mod template;

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicUsize = AtomicUsize::new(0);

macro_rules! run_test {
	($test:path) => {{
		print!("Running test: {}", stringify!($test));
		let runtime = TestRuntime::new(stringify!($test)).expect("Failed to create test runtime");
		TOTAL.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
		if let Err(error) = $test(&runtime).await {
			println!("  FAIL\n{error:?}");
			FAILED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
		} else {
			println!("  PASS");
		}
	}};
}

#[tokio::main]
async fn main() -> ExitCode {
	println!("Running tests...");
	run_test!(general::test_create);
	run_test!(general::test_legacy_base_migrates);
	run_test!(general::test_instances_inherit_base);
	run_test!(template::apply_without_lock);
	run_test!(template::apply_inherited_components);
	run_test!(template::apply_with_existing_lock);
	run_test!(template::apply_removes_stale_component);
	run_test!(template::apply_updates_component_contents);
	run_test!(template::apply_updates_component_path);
	run_test!(template::apply_updates_component_merge_mode);
	run_test!(template::file_component_hash_is_stable);
	run_test!(template::file_transfer_instance);
	#[cfg(unix)]
	run_test!(template::file_component_discovery_skips_symlinks);
	run_test!(template::directory_component_hash_is_stable);
	run_test!(template::directory_file_blobs_are_shared);
	run_test!(template::file_merge_under_existing);
	run_test!(template::file_merge_under_missing);
	run_test!(template::file_remove_empty_hash);
	run_test!(template::file_merge_over_existing);
	run_test!(template::file_merge_over_missing);
	run_test!(template::file_replace_existing);
	run_test!(template::file_replace_missing);
	run_test!(template::file_skip_existing);
	run_test!(template::file_skip_missing);
	run_test!(template::json_component_hash_is_stable);
	run_test!(template::json_transfer_instance);
	run_test!(template::json_merge_under_existing);
	run_test!(template::json_merge_under_missing);
	run_test!(template::json_remove_empty_hash);
	run_test!(template::json_merge_over_existing);
	run_test!(template::json_merge_over_missing);
	run_test!(template::json_replace_existing);
	run_test!(template::json_replace_missing);
	run_test!(template::json_skip_existing);
	run_test!(template::json_skip_missing);
	run_test!(template::json_merge_over_removal_preserves_user_edits);
	run_test!(template::json_replace_removal_preserves_user_edits);
	run_test!(template::json_replace_restores_null_pretemplate);
	run_test!(template::json_merge_under_removes_missing_nested_selection);
	run_test!(template::directory_merge_under_existing);
	run_test!(template::directory_merge_under_missing);
	run_test!(template::directory_merge_over_existing);
	run_test!(template::directory_merge_over_missing);
	run_test!(template::directory_replace_existing);
	run_test!(template::directory_replace_missing);
	run_test!(template::directory_skip_existing);
	run_test!(template::directory_skip_missing);
	run_test!(template::edit_instance_file_component);
	run_test!(template::edit_stored_file_component);
	run_test!(template::remove_stored_file_component_subpath);
	run_test!(template::edit_stored_file_component_removes_unused_old_hash);
	run_test!(template::edit_instance_json_component);
	run_test!(template::edit_stored_json_component);
	run_test!(template::remove_stored_json_component_subpath);
	run_test!(template::edit_stored_json_component_removes_unused_old_hash);

	let total = TOTAL.load(std::sync::atomic::Ordering::SeqCst);
	let failed = FAILED.load(std::sync::atomic::Ordering::SeqCst);
	println!("{}/{} tests passed", total - failed, total);
	if failed > 0 {
		println!("ERR: {} tests failed", failed);
		ExitCode::FAILURE
	} else {
		println!("All tests passed");
		ExitCode::SUCCESS
	}
}

struct TestRuntime {
	paths: Paths,
}

impl TestRuntime {
	fn new(test_name: &str) -> anyhow::Result<Self> {
		let test_name = test_name.replace("::", "/");
		let dir = std::env::current_dir()?.join("nitro_test");
		let test_dir = dir.join(test_name);
		if test_dir.exists() {
			std::fs::remove_dir_all(&test_dir)?;
		}
		let paths = Paths::with_dirs(test_dir.join("config"), test_dir.join("data"));

		std::fs::create_dir_all(&paths.internal)?;
		std::fs::create_dir_all(&paths.config)?;

		Ok(Self { paths })
	}

	#[allow(dead_code)]
	async fn config(&self) -> anyhow::Result<Config> {
		self.config_with_output(&mut Simple(MessageLevel::Trace))
			.await
	}

	async fn config_with_output(&self, o: &mut impl NitroOutput) -> anyhow::Result<Config> {
		Config::load(
			&Config::get_path(&self.paths),
			PluginManager::new(&self.paths),
			true,
			&self.paths,
			ClientId::new(String::new()),
			o,
		)
		.await
	}
}

fn assert(condition: bool, message: &str) -> anyhow::Result<()> {
	if !condition {
		Err(anyhow::anyhow!("Assertion failed: {}", message))
	} else {
		Ok(())
	}
}

fn assert_eq<T: std::fmt::Debug + PartialEq>(a: T, b: T, message: &str) -> anyhow::Result<()> {
	if a != b {
		Err(anyhow::anyhow!(
			"Assertion failed: {}. Left: {:?}, Right: {:?}",
			message,
			a,
			b
		))
	} else {
		Ok(())
	}
}

fn assert_file_exists(path: &std::path::Path) -> anyhow::Result<()> {
	if !path.exists() {
		Err(anyhow::anyhow!(
			"Assertion failed: File does not exist: {}",
			path.display()
		))
	} else {
		Ok(())
	}
}

fn assert_file_not_exists(path: &std::path::Path) -> anyhow::Result<()> {
	if path.exists() {
		Err(anyhow::anyhow!(
			"Assertion failed: File exists: {}",
			path.display()
		))
	} else {
		Ok(())
	}
}

fn assert_file(path: &std::path::Path, expected_content: &str) -> anyhow::Result<()> {
	if !path.exists() {
		return Err(anyhow::anyhow!(
			"Assertion failed: File does not exist: {}",
			path.display()
		));
	}

	let content = std::fs::read_to_string(path)?;
	let mut fail = false;
	for (i, (l1, l2)) in content.lines().zip(expected_content.lines()).enumerate() {
		if l1 != l2 {
			fail = true;
			eprintln!(
				"Assertion failed: File content does not match at line {}. Expected: '{}', Actual: '{}'",
				i + 1,
				l2,
				l1
			);
		}
	}
	if fail {
		return Err(anyhow::anyhow!(
			"Assertion failed: File content does not match"
		));
	}
	if content.len() != expected_content.len() {
		return Err(anyhow::anyhow!(
			"Assertion failed: File content length does not match. Expected: {}, Actual: {}",
			expected_content.len(),
			content.len()
		));
	}

	Ok(())
}
