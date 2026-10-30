//! OAuth apps for "Sign in with browser" (screens 21.1–21.2).
//!
//! Browser sign-in needs an OAuth app registered with each provider. Fill
//! in its client id here, or set the variable when building (or running)
//! Funnel, e.g. `FUNNEL_GITHUB_CLIENT_ID=Iv1.abc make mac`. Until then the
//! sign-in dialog offers a personal access token instead, which works the
//! same for push and pull.
//!
//! - GitHub: Settings › Developer settings › OAuth Apps, with "Enable Device
//!   Flow" ticked. Scopes requested: `repo read:user`.
//! - GitLab (gitlab.com): User settings › Applications, not confidential,
//!   scopes `read_repository write_repository read_user`. Self-hosted
//!   servers need their own app, so they use a token.
//! - Bitbucket has no device flow; it uses a token.

const GITHUB: Option<&str> = option_env!("FUNNEL_GITHUB_CLIENT_ID");
const GITLAB: Option<&str> = option_env!("FUNNEL_GITLAB_CLIENT_ID");

fn pick(build: Option<&str>, var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .or_else(|| build.map(str::to_string))
        .filter(|s| !s.trim().is_empty())
}

pub fn github_client_id() -> Option<String> {
    pick(GITHUB, "FUNNEL_GITHUB_CLIENT_ID")
}

pub fn gitlab_client_id() -> Option<String> {
    pick(GITLAB, "FUNNEL_GITLAB_CLIENT_ID")
}
