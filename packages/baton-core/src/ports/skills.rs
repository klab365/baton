use crate::{domain::project::Skill, ports::skill_downloader::DownloadedSkillFile};

pub trait SkillRepository: Send + Sync {
    fn list(&self) -> Result<Vec<Skill>, String>;
    /// Whether anything is stored under this ID, including skills `list` skips as invalid.
    fn exists(&self, id: &str) -> Result<bool, String>;
    fn save(&self, skill: &Skill) -> Result<(), String>;
    /// Install a downloaded skill, replacing any existing one only after it is fully written.
    fn save_imported(&self, skill: &Skill, files: &[DownloadedSkillFile]) -> Result<(), String>;
    fn delete(&self, id: &str) -> Result<(), String>;
}
