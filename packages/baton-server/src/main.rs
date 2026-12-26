use std::{env, path::PathBuf};

fn main() -> anyhow::Result<()> {
    baton_server::block_on(run())
}

async fn run() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let project_dir = env::var_os("BATON_PROJECT_DIR")
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let host = env::var("BATON_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = match env::var("BATON_PORT") {
        Ok(value) => value.parse::<u16>().map_err(|_| {
            anyhow::anyhow!("Invalid BATON_PORT '{value}': expected an integer between 0 and 65535")
        })?,
        Err(env::VarError::NotPresent) => 5173,
        Err(error) => anyhow::bail!(
            "Invalid BATON_PORT: expected a Unicode integer between 0 and 65535 ({error})"
        ),
    };
    baton_server::serve(project_dir, &host, port).await
}
