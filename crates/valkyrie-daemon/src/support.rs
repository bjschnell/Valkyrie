//! Files an agent loads by path, written before each of its sessions starts:
//! pi's extension and `valkyrie` skill (backlog #389). Rewritten every spawn, so
//! a moved or upgraded valk is what the next session runs.

use anyhow::Result;
use std::path::Path;

/// Writes `agent`'s files into `dir`; most agents have none.
pub fn write(agent: &str, dir: &Path, hook_exe: &Path) -> Result<()> {
    if agent == "claude" {
        return claude(dir, hook_exe);
    }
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

/// Claude's session-only plugin (backlog #533): the `valkyrie` skill, which
/// `--plugin-dir` loads for the sessions Valkyrie starts.
fn claude(dir: &Path, hook_exe: &Path) -> Result<()> {
    let plugin = dir.join(valkyrie_agents::CLAUDE_PLUGIN_DIR);
    let skill = plugin.join("skills/valkyrie");
    valkyrie_proto::private_dir_all(&plugin.join(".claude-plugin"))?;
    valkyrie_proto::private_dir_all(&skill)?;
    valkyrie_context::write_atomic(
        &plugin.join(".claude-plugin/plugin.json"),
        "{\"name\": \"valkyrie\", \"description\": \"How to reach the user's Valkyrie state: \
         decisions, backlog, docs, wrap-ups.\"}\n",
    )?;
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
        write("codex", &dir.join("codex"), Path::new("/bin/valk")).unwrap();
        assert!(!dir.join("codex").exists());
        // Claude: the session-only plugin with the `valkyrie` skill (#533).
        let claude = dir.join("claude");
        write("claude", &claude, Path::new("/nowhere/valk")).unwrap();
        let plugin = claude.join(valkyrie_agents::CLAUDE_PLUGIN_DIR);
        let manifest = std::fs::read_to_string(plugin.join(".claude-plugin/plugin.json")).unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&manifest).is_ok(),
            "{manifest}"
        );
        let skill = std::fs::read_to_string(plugin.join("skills/valkyrie/SKILL.md")).unwrap();
        assert!(skill.starts_with("---\nname: valkyrie\n") && skill.contains("todo add"));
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
