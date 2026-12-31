use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn main() {
    if let Some(git_dir) = git(&["rev-parse", "--git-dir"]) {
        for path in [
            format!("{git_dir}/HEAD"),
            format!("{git_dir}/packed-refs"),
            format!("{git_dir}/refs/heads"),
            format!("{git_dir}/refs/tags"),
        ] {
            if Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
    }

    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let label = match (
        git(&["describe", "--tags", "--exact-match"]),
        git(&["rev-parse", "--short", "HEAD"]),
    ) {
        (Some(_), _) => format!("Version {version}"),
        (None, Some(hash)) => format!("Version {hash}"),
        (None, None) => format!("Version {version}"),
    };
    println!("cargo:rustc-env=DASHCAM_ABOUT_VERSION={label}");
}
