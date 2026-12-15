//! Files an agent loads by path, written before each of its sessions starts:
//! pi's extension and `valkyrie` skill (backlog #389). Rewritten every spawn, so
//! a moved or upgraded valk is what the next session runs.

use anyhow::Result;
use std::path::Path;

/// Writes `agent`'s files into `dir`; most agents have none.
pub fn write(agent: &str, dir: &Path, hook_exe: &Path) -> Result<()> {
    if agent != "pi" {
        return Ok(());
    }
    use valkyrie_agents::pi;
    let skill = dir.join(pi::SKILL_DIR);
    valkyrie_proto::private_dir_all(&skill)?;
    valkyrie_context::write_atomic(&dir.join(pi::EXTENSION), &pi::extension(hook_exe))?;
    let valk = valkyrie_context::valk_command_for(hook_exe);
    valkyrie_context::write_atomic(
        &skill.join("SKILL.md"),
        &valkyrie_context::inject::skill_file(&valk),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pi_files_and_nothing_for_others() {
        let dir = std::env::temp_dir().join(format!("valkyrie-support-{}", std::process::id()));
        write("claude", &dir.join("claude"), Path::new("/bin/valk")).unwrap();
        assert!(!dir.join("claude").exists());
        let pi = dir.join("pi");
        write("pi", &pi, Path::new("/nowhere/valk")).unwrap();
        let ext = std::fs::read_to_string(pi.join("valk-pi.js")).unwrap();
        assert!(ext.contains(r#"const VALK = "/nowhere/valk";"#));
        let skill = std::fs::read_to_string(pi.join("valkyrie/SKILL.md")).unwrap();
        assert!(skill.starts_with("---\nname: valkyrie\ndescription: "));
        assert!(skill.contains("todo add"));
        // Again, over the old ones.
        write("pi", &pi, Path::new("/nowhere/valk")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
