use std::env;
use std::path::Path;
use std::process::Command;

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_digits_only(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn parse_pr_from_ref(git_ref: &str) -> Option<String> {
    let rest = git_ref.strip_prefix("refs/pull/")?;
    let number = rest.split('/').next()?;
    parse_digits_only(number)
}

fn parse_pr_from_branch(branch: &str) -> Option<String> {
    let lower = branch.to_ascii_lowercase();
    for prefix in ["pr-", "pr/", "/pr-", "/pr/", "-pr-", "_pr_"] {
        if let Some(idx) = lower.find(prefix) {
            let after = &lower[idx + prefix.len()..];
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                let next_ch = after.chars().nth(digits.len());
                let at_boundary = next_ch.is_none_or(|c| matches!(c, '-' | '_' | '/' | '.'));
                if at_boundary {
                    return Some(digits);
                }
            }
        }
    }
    None
}

fn shorten_commit(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "unknown".to_owned();
    }
    trimmed.chars().take(7).collect()
}

fn resolve_branch(github_ref: Option<&str>) -> String {
    if let Some(branch) = non_empty_env("RUSTMIX_BUILD_BRANCH") {
        return branch;
    }
    if let Some(head_ref) = non_empty_env("GITHUB_HEAD_REF") {
        return head_ref;
    }
    if let Some(ref_name) = non_empty_env("GITHUB_REF_NAME") {
        // Avoid treating "123/merge" from refs/pull/123/merge as a branch name.
        let is_pr_merge = github_ref.is_some_and(|r| r.starts_with("refs/pull/"));
        if !is_pr_merge {
            return ref_name;
        }
    }
    if let Some(git_branch) = git_output(&["rev-parse", "--abbrev-ref", "HEAD"]) {
        if git_branch == "HEAD" {
            return "detached".to_owned();
        }
        return git_branch;
    }
    "local".to_owned()
}

fn resolve_commit() -> String {
    if let Some(commit) = non_empty_env("RUSTMIX_BUILD_COMMIT") {
        return shorten_commit(&commit);
    }
    if let Some(sha) = non_empty_env("GITHUB_SHA") {
        return shorten_commit(&sha);
    }
    if let Some(short) = git_output(&["rev-parse", "--short=7", "HEAD"]) {
        return shorten_commit(&short);
    }
    "unknown".to_owned()
}

fn resolve_pr(github_ref: Option<&str>, branch: &str) -> String {
    if let Some(pr) = non_empty_env("RUSTMIX_BUILD_PR").and_then(|v| parse_digits_only(&v)) {
        return pr;
    }
    if let Some(pr) = non_empty_env("PR_NUMBER").and_then(|v| parse_digits_only(&v)) {
        return pr;
    }
    if let Some(pr) = github_ref.and_then(parse_pr_from_ref) {
        return pr;
    }
    if let Some(pr) = parse_pr_from_branch(branch) {
        return pr;
    }
    String::new()
}

fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn resolve_build_label(branch: &str, github_ref: Option<&str>, is_dev: bool) -> String {
    if !is_dev {
        return "Release".to_owned();
    }
    if let Some(explicit) = non_empty_env("RUSTMIX_BUILD_LABEL") {
        return explicit;
    }
    let event_name = non_empty_env("GITHUB_EVENT_NAME").unwrap_or_default();
    let is_pr = event_name == "pull_request"
        || github_ref.is_some_and(|r| r.starts_with("refs/pull/"))
        || non_empty_env("RUSTMIX_BUILD_PR")
            .and_then(|v| parse_digits_only(&v))
            .is_some()
        || non_empty_env("PR_NUMBER")
            .and_then(|v| parse_digits_only(&v))
            .is_some();
    if is_pr {
        return "Test build".to_owned();
    }
    let lower_branch = branch.to_ascii_lowercase();
    let lower_ref = github_ref.unwrap_or_default().to_ascii_lowercase();
    if lower_branch == "beta"
        || lower_ref == "refs/heads/beta"
        || (lower_ref.starts_with("refs/tags/v") && lower_ref.contains("-beta"))
    {
        return "Beta".to_owned();
    }
    if lower_branch == "development"
        || lower_ref == "refs/heads/development"
        || (lower_ref.starts_with("refs/tags/v") && lower_ref.contains("-dev"))
    {
        return "Development".to_owned();
    }
    "Test build".to_owned()
}

/// Determines whether the build should enable dev-only UI and identity metadata.
///
/// Hard production guard (cannot be overridden by `RUSTMIX_DEV_BUILD`):
/// - `main` branch (`GITHUB_REF=refs/heads/main`, resolved `branch == "main"`, `GITHUB_REF_NAME=main` outside PRs, or actual git `HEAD` on `main`)
/// - stable release tags (`refs/tags/v*` without `-dev` or `-beta`)
///
/// Outside `main`/stable release builds, `RUSTMIX_DEV_BUILD` may explicitly enable or disable dev mode.
fn resolve_is_dev_build(branch: &str, github_ref: Option<&str>) -> bool {
    let lower_branch = branch.to_ascii_lowercase();
    let lower_ref = github_ref.unwrap_or_default().to_ascii_lowercase();
    let lower_ref_name = non_empty_env("GITHUB_REF_NAME")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let git_head_is_main = git_output(&["rev-parse", "--abbrev-ref", "HEAD"])
        .is_some_and(|b| b.eq_ignore_ascii_case("main"));
    let is_main_ref = lower_ref == "refs/heads/main"
        || lower_branch == "main"
        || (lower_ref_name == "main" && !lower_ref.starts_with("refs/pull/"))
        || git_head_is_main;
    let is_prod_tag = lower_ref.starts_with("refs/tags/v")
        && !lower_ref.contains("-dev")
        && !lower_ref.contains("-beta");
    if is_main_ref || is_prod_tag {
        return false;
    }

    if let Some(flag) = non_empty_env("RUSTMIX_DEV_BUILD").and_then(|v| parse_bool_flag(&v)) {
        return flag;
    }

    let profile = non_empty_env("PROFILE").unwrap_or_default();
    let event_name = non_empty_env("GITHUB_EVENT_NAME").unwrap_or_default();

    profile == "debug"
        || lower_branch == "development"
        || lower_branch == "beta"
        || lower_ref == "refs/heads/development"
        || lower_ref == "refs/heads/beta"
        || event_name == "pull_request"
        || lower_ref.starts_with("refs/pull/")
        || (lower_ref.starts_with("refs/tags/v")
            && (lower_ref.contains("-dev") || lower_ref.contains("-beta")))
}

fn watch_path_or_nearest_parent(path: &Path) {
    if path.exists() {
        println!("cargo::rerun-if-changed={}", path.display());
        return;
    }
    // Watch only the nearest existing ancestor directory (not the missing path itself):
    // Cargo treats missing rerun-if-changed paths as permanently dirty, forcing every
    // subsequent build to rerun the build script and recompile the crate.
    for ancestor in path.ancestors().skip(1) {
        if !ancestor.as_os_str().is_empty() && ancestor.exists() {
            println!("cargo::rerun-if-changed={}", ancestor.display());
            break;
        }
    }
}

fn watch_git_refs() {
    if let Some(head_path) = git_output(&["rev-parse", "--git-path", "HEAD"]) {
        watch_path_or_nearest_parent(Path::new(&head_path));
    }
    if let Some(packed_refs) = git_output(&["rev-parse", "--git-path", "packed-refs"]) {
        watch_path_or_nearest_parent(Path::new(&packed_refs));
    }
    if let Some(sym_ref) = git_output(&["symbolic-ref", "-q", "HEAD"])
        && let Some(ref_path) = git_output(&["rev-parse", "--git-path", &sym_ref])
    {
        watch_path_or_nearest_parent(Path::new(&ref_path));
    }
}

fn main() {
    #[cfg(feature = "self-contained")]
    windows_reactor_setup::as_self_contained();

    println!("cargo::rustc-check-cfg=cfg(dev_build)");

    for var in [
        "RUSTMIX_DEV_BUILD",
        "RUSTMIX_BUILD_LABEL",
        "RUSTMIX_BUILD_BRANCH",
        "RUSTMIX_BUILD_COMMIT",
        "RUSTMIX_BUILD_PR",
        "PR_NUMBER",
        "GITHUB_REF",
        "GITHUB_REF_NAME",
        "GITHUB_HEAD_REF",
        "GITHUB_SHA",
        "GITHUB_EVENT_NAME",
        "PROFILE",
    ] {
        println!("cargo::rerun-if-env-changed={var}");
    }
    watch_git_refs();

    let github_ref = non_empty_env("GITHUB_REF");
    let branch = resolve_branch(github_ref.as_deref());
    let commit = resolve_commit();
    let pr = resolve_pr(github_ref.as_deref(), &branch);
    let is_dev = resolve_is_dev_build(&branch, github_ref.as_deref());
    let label = resolve_build_label(&branch, github_ref.as_deref(), is_dev);

    println!("cargo::rustc-env=RUSTMIX_BUILD_BRANCH={branch}");
    println!("cargo::rustc-env=RUSTMIX_BUILD_COMMIT={commit}");
    println!("cargo::rustc-env=RUSTMIX_BUILD_PR={pr}");
    println!("cargo::rustc-env=RUSTMIX_BUILD_LABEL={label}");
    println!(
        "cargo::rustc-env=RUSTMIX_IS_DEV_BUILD={}",
        if is_dev { "1" } else { "0" }
    );
    if is_dev {
        println!("cargo::rustc-cfg=dev_build");
    }
}
