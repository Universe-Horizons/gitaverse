use std::process::Command;

/// The current branch, from the local `git`.
pub fn current_branch() -> std::io::Result<String> {
    let out = Command::new("git").args(["branch", "--show-current"]).output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
