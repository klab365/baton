//! Child process groups owned by Baton, tracked so shutdown can stop agents and shell steps.
use std::{
    collections::BTreeSet,
    ops::{Deref, DerefMut},
    process::{Child, Command},
    sync::{Mutex, MutexGuard},
};

static GROUPS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn groups() -> MutexGuard<'static, BTreeSet<u32>> {
    GROUPS.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(unix)]
fn kill_group(id: u32) {
    // SAFETY: `kill` has no memory-safety preconditions; `id` leads a group we created.
    unsafe {
        libc::kill(-(id as i32), libc::SIGKILL);
    }
}

/// A child leading its own process group. Dropping it stops the child if it is still running.
pub(crate) struct ProcessGroup(Child);

impl ProcessGroup {
    pub(crate) fn spawn(command: &mut Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        // Spawning under the lock means shutdown cannot miss a child being created.
        let mut groups = groups();
        let child = command.spawn()?;
        groups.insert(child.id());
        Ok(Self(child))
    }

    // shortcut: kills the initial process group only; use an OS job object/subreaper if tools may detach descendants.
    pub(crate) fn kill_tree(&mut self) {
        #[cfg(unix)]
        kill_group(self.0.id());
        let _ = self.0.kill();
    }
}

impl Deref for ProcessGroup {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}
impl DerefMut for ProcessGroup {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let mut groups = groups();
        if matches!(self.0.try_wait(), Ok(None)) {
            self.kill_tree();
            let _ = self.0.wait();
        }
        groups.remove(&self.0.id());
    }
}

/// Kill every tracked process group. Call once, immediately before exiting.
///
/// The registry stays locked: no new child can start, and threads waiting on a killed child
/// cannot record it as an ordinary step failure. Their runs stay `running` on disk, so the
/// next start recovers them as interrupted.
pub fn terminate_all() {
    let groups = groups();
    #[cfg(unix)]
    for id in groups.iter() {
        kill_group(*id);
    }
    std::mem::forget(groups);
}
