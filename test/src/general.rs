use nitrolaunch::shared::output::TestOutput;

use crate::{TestRuntime, assert, assert_file, assert_file_exists};

pub async fn test_create(rt: &TestRuntime) -> anyhow::Result<()> {
	let mut o = TestOutput(Vec::new());
	rt.config_with_output(&mut o).await?;
	assert(
		o.0.is_empty(),
		&format!("Expected no warnings, got {:?}", o.0),
	)?;
	assert_file_exists(&rt.paths.config.join("nitro.json"))?;
	assert_file(
		&rt.paths.internal.join("nitro_version"),
		nitrolaunch::VERSION,
	)?;

	Ok(())
}
