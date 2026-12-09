use crate::{TestRuntime, assert_file, assert_file_exists};

pub async fn test_create(rt: &TestRuntime) -> anyhow::Result<()> {
	rt.config().await?;
	assert_file_exists(&rt.paths.config.join("nitro.json"))?;
	assert_file(
		&rt.paths.internal.join("nitro_version"),
		nitrolaunch::VERSION,
	)?;

	Ok(())
}
