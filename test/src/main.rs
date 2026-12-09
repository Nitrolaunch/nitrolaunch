use std::{process::ExitCode, sync::atomic::AtomicBool};

use nitrolaunch::{
	config::Config,
	core::auth_crate::mc::ClientId,
	io::paths::Paths,
	plugin::PluginManager,
	shared::output::{MessageLevel, Simple},
};

mod general;
mod template;

static FAILURE: AtomicBool = AtomicBool::new(false);

macro_rules! run_test {
	($test:path) => {{
		print!("Running test: {}", stringify!($test));
		let runtime = TestRuntime::new(stringify!($test)).expect("Failed to create test runtime");
		if let Err(error) = $test(&runtime).await {
			eprintln!("  FAIL: {error:?}");
			FAILURE.store(true, std::sync::atomic::Ordering::SeqCst);
		} else {
			println!("  PASS");
		}
	}};
}

#[tokio::main]
async fn main() -> ExitCode {
	println!("Running tests...");
	run_test!(general::test_create);
	run_test!(template::test_file_component_applies_nested_file);
	run_test!(template::test_file_component_skips_existing_file);
	run_test!(template::test_file_component_removes_applied_file);

	if FAILURE.load(std::sync::atomic::Ordering::SeqCst) {
		println!("Some tests failed");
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
		let paths = Paths::with_dirs(test_dir.join("config"), test_dir.join("data"));

		std::fs::create_dir_all(&paths.internal)?;
		std::fs::create_dir_all(&paths.config)?;

		Ok(Self { paths })
	}

	async fn config(&self) -> anyhow::Result<Config> {
		Config::load(
			&Config::get_path(&self.paths),
			PluginManager::new(&self.paths),
			true,
			&self.paths,
			ClientId::new(String::new()),
			&mut Simple(MessageLevel::Trace),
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
