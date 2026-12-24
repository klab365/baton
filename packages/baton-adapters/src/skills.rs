use baton_core::{
    domain::project::Skill,
    ports::{skill_downloader::DownloadedSkillFile, skills::SkillRepository},
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub struct FilesystemSkillRepository {
    root: PathBuf,
}
fn reject_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(format!(
            "Skill paths cannot be symlinks: {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
fn render(skill: &Skill) -> String {
    let frontmatter = if skill.metadata.is_empty() {
        format!(
            "name: {}\ndescription: |\n{}",
            skill.id,
            skill
                .description
                .lines()
                .map(|line| format!("  {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else {
        skill.metadata.clone()
    };
    format!("---\n{frontmatter}\n---\n{}", skill.instructions)
}
/// Write a complete imported skill into a new directory.
fn stage(root: &Path, skill: &Skill, files: &[DownloadedSkillFile]) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    fs::write(root.join("SKILL.md"), render(skill)).map_err(|error| error.to_string())?;
    for file in files.iter().filter(|file| file.path != "SKILL.md") {
        let relative = Path::new(&file.path);
        if !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(format!("Invalid imported skill file path {:?}", file.path));
        }
        let target = root.join(relative);
        let parent = target.parent().ok_or("Imported skill file has no parent")?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        fs::write(target, &file.contents).map_err(|error| error.to_string())?;
    }
    Ok(())
}
impl FilesystemSkillRepository {
    pub fn new(project_dir: PathBuf) -> Self {
        Self {
            root: project_dir.join(".agents/skills"),
        }
    }
    fn file(&self, id: &str) -> Result<PathBuf, String> {
        baton_core::features::skills::validate(&Skill {
            id: id.into(),
            description: "validation".into(),
            metadata: String::new(),
            instructions: "validation".into(),
        })?;
        reject_symlink(self.root.parent().unwrap())?;
        reject_symlink(&self.root)?;
        let dir = self.root.join(id);
        reject_symlink(&dir)?;
        let file = dir.join("SKILL.md");
        reject_symlink(&file)?;
        Ok(file)
    }
    fn read(&self, name: &std::ffi::OsStr) -> Result<Option<Skill>, String> {
        let id = name.to_str().ok_or("Skill ID must be UTF-8")?;
        let file = self.file(id)?;
        if !file.exists() {
            return Ok(None);
        }
        let source = fs::read_to_string(&file)
            .map_err(|e| format!("Could not read {}: {e}", file.display()))?;
        let skill = baton_core::features::skills::parse_skill(&source, id.into())?;
        baton_core::features::skills::validate(&skill)?;
        Ok(Some(skill))
    }
}
impl SkillRepository for FilesystemSkillRepository {
    fn list(&self) -> Result<Vec<Skill>, String> {
        reject_symlink(self.root.parent().unwrap())?;
        reject_symlink(&self.root)?;
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut skills = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                continue;
            }
            // One unusable skill must not hide the others; agents assigned to it fail validation.
            match self.read(&entry.file_name()) {
                Ok(Some(skill)) => skills.push(skill),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(skill = %entry.path().display(), %error, "Skipping invalid skill");
                }
            }
        }
        skills.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(skills)
    }
    fn exists(&self, id: &str) -> Result<bool, String> {
        Ok(self.file(id)?.exists())
    }
    fn save(&self, skill: &Skill) -> Result<(), String> {
        baton_core::features::skills::validate(skill)?;
        let file = self.file(&skill.id)?;
        let parent = file.parent().unwrap();
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let instructions = render(skill);
        let temporary = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            output
                .write_all(instructions.as_bytes())
                .map_err(|e| e.to_string())?;
            output.sync_all().map_err(|e| e.to_string())?;
            fs::rename(&temporary, file).map_err(|e| e.to_string())
        })();
        let _ = fs::remove_file(temporary);
        result
    }
    fn save_imported(&self, skill: &Skill, files: &[DownloadedSkillFile]) -> Result<(), String> {
        baton_core::features::skills::validate(skill)?;
        let target = self.file(&skill.id)?.parent().unwrap().to_path_buf();
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        // Stage beside the skills directory: same filesystem, but never listed as a skill.
        let staging = self
            .root
            .with_file_name(format!(".skill-import-{}", uuid::Uuid::new_v4()));
        let (staged, previous) = (staging.join("new"), staging.join("old"));
        let result = stage(&staged, skill, files).and_then(|()| {
            let replaces = target.exists();
            if replaces {
                fs::rename(&target, &previous).map_err(|error| error.to_string())?;
            }
            fs::rename(&staged, &target).map_err(|error| {
                if replaces {
                    let _ = fs::rename(&previous, &target);
                }
                error.to_string()
            })
        });
        // Keep the directory if restoring the previous version failed.
        if result.is_ok() || !previous.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        let file = self.file(id)?;
        fs::remove_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_id_description_block_and_instructions() {
        let temp = tempfile::tempdir().unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        let mut skill = Skill {
            id: "style".into(),
            description: "Tone rules\nKeep it concise".into(),
            metadata: String::new(),
            instructions: "Be concise".into(),
        };
        repo.save(&skill).unwrap();
        let saved = repo.list().unwrap().remove(0);
        let stored = fs::read_to_string(temp.path().join(".agents/skills/style/SKILL.md")).unwrap();
        assert!(stored.contains("description: |\n  Tone rules\n  Keep it concise"));
        assert!(stored.contains("name: style\n"));
        assert_eq!(saved.id, skill.id);
        assert_eq!(saved.description, "Tone rules\nKeep it concise");
        assert_eq!(saved.instructions, "Be concise");
        skill = saved;
        skill.instructions = "Be concise".into();
        repo.save(&skill).unwrap();
        assert_eq!(repo.list().unwrap()[0].description, skill.description);
        assert_eq!(repo.list().unwrap()[0].instructions, skill.instructions);
        assert_eq!(
            baton_core::features::skills::resolve(
                &baton_core::domain::project::Agent {
                    id: "a".into(),
                    instructions: String::new(),
                    runtime_kind: Default::default(),
                    model: None,
                    credential_id: None,
                    skill_ids: vec!["style".into()],
                    allowed_tools: None,
                    thinking_level: None
                },
                &repo.list().unwrap()
            )
            .unwrap()
            .instructions,
            "\n\nAssigned skill style:\nBe concise"
        );
        repo.delete("style").unwrap();
        assert!(repo.list().unwrap().is_empty());
        skill.id = "../escape".into();
        assert!(repo.save(&skill).is_err());
    }
    #[test]
    fn saves_imported_companion_files() {
        let temp = tempfile::tempdir().unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        let skill = Skill {
            id: "bundle".into(),
            description: "A bundle".into(),
            metadata: String::new(),
            instructions: "Use references/example.md".into(),
        };
        repo.save_imported(
            &skill,
            &[DownloadedSkillFile {
                path: "references/example.md".into(),
                contents: b"Example".to_vec(),
            }],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(
                temp.path()
                    .join(".agents/skills/bundle/references/example.md")
            )
            .unwrap(),
            "Example"
        );
    }
    #[test]
    fn failed_import_keeps_the_existing_skill() {
        let temp = tempfile::tempdir().unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        let skill = |instructions: &str| Skill {
            id: "bundle".into(),
            description: "A bundle".into(),
            metadata: String::new(),
            instructions: instructions.into(),
        };
        let file = |path: &str| DownloadedSkillFile {
            path: path.into(),
            contents: b"data".to_vec(),
        };
        repo.save_imported(&skill("old"), &[file("old.md")])
            .unwrap();
        assert!(
            repo.save_imported(&skill("new"), &[file("../escape")])
                .is_err()
        );
        assert_eq!(repo.list().unwrap()[0].instructions, "old");
        repo.save_imported(&skill("new"), &[file("new.md")])
            .unwrap();
        assert_eq!(repo.list().unwrap()[0].instructions, "new");
        let directory = temp.path().join(".agents/skills/bundle");
        assert!(directory.join("new.md").exists() && !directory.join("old.md").exists());
        assert_eq!(
            fs::read_dir(temp.path().join(".agents")).unwrap().count(),
            1
        );
    }
    #[test]
    fn invalid_skills_do_not_hide_valid_ones() {
        let temp = tempfile::tempdir().unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        for (id, source) in [
            ("unterminated", "---\nname: x"),
            ("closed-at-end", "---\nname: x\n---"),
            ("valid", "---\nname: valid\n---\nInstructions"),
        ] {
            let directory = temp.path().join(".agents/skills").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("SKILL.md"), source).unwrap();
        }
        let ids: Vec<_> = repo.list().unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["valid"]);
        assert!(repo.exists("unterminated").unwrap());
        assert!(!repo.exists("absent").unwrap());
    }
    #[test]
    fn ignores_skill_directories_without_a_skill_file() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join(".agents/skills/deleted")).unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        assert!(repo.list().unwrap().is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join(".agents")).unwrap();
        std::os::unix::fs::symlink(outside.path(), temp.path().join(".agents/skills")).unwrap();
        let repo = FilesystemSkillRepository::new(temp.path().into());
        assert!(repo.list().is_err());
        assert!(repo.delete("test").is_err());
    }
}
