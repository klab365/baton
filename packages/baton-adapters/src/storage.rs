//! Machine-local, per-project storage for runtime sessions, outside the workspace.
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Base directory shared by all projects. The names are kept so existing sessions stay reachable.
pub fn base_directory() -> Result<PathBuf, String> {
    match std::env::var_os("BATON_CREDENTIAL_DIR") {
        Some(root) => Ok(PathBuf::from(root)),
        None => std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".local/share/baton/credentials"))
            .ok_or_else(|| "Local storage is unavailable; HOME is not set".into()),
    }
}

pub fn project_directory(project: &Path) -> Result<PathBuf, String> {
    project_directory_in(project, &base_directory()?)
}

pub fn project_directory_in(project: &Path, base: &Path) -> Result<PathBuf, String> {
    let project = project
        .canonicalize()
        .map_err(|_| "Project directory is unavailable")?;
    if !project.is_dir() {
        return Err("Project path is not a directory".into());
    }
    let root = |id: &str| {
        uuid::Uuid::parse_str(id)
            .map(|id| base.join("projects").join(id.to_string()))
            .map_err(|_| "Project storage identity is invalid".to_owned())
    };
    match fs::read_to_string(project.join(".baton/project.yml")) {
        Ok(contents) => {
            let config: serde_yaml_ng::Value = serde_yaml_ng::from_str(&contents)
                .map_err(|_| "Project configuration is invalid")?;
            if let Some(id) = config.get("projectId") {
                return root(id.as_str().ok_or("Project storage identity is invalid")?);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("Project configuration is unavailable".into()),
    }
    let unavailable = |_| "Project identity storage is unavailable".to_owned();
    let directory = project.join(".baton/runs");
    fs::create_dir_all(&directory).map_err(unavailable)?;
    let identity = directory.join("credential-project-id");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&identity) {
        Ok(mut file) => file
            .write_all(uuid::Uuid::now_v7().to_string().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(unavailable)?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(unavailable(error)),
    }
    root(&fs::read_to_string(identity).map_err(unavailable)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_storage_is_isolated_and_identity_survives_move() {
        let temp = tempfile::tempdir().unwrap();
        let [first, second, moved, base] =
            ["first", "second", "moved", "base"].map(|name| temp.path().join(name));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let first_root = project_directory_in(&first, &base).unwrap();
        assert_ne!(first_root, project_directory_in(&second, &base).unwrap());
        fs::rename(&first, &moved).unwrap();
        assert_eq!(first_root, project_directory_in(&moved, &base).unwrap());
    }
}
