use super::fixtures::fixture_url;
use std::env;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliError {
    pub(crate) message: String,
    pub(crate) exit_code: i32,
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

#[derive(Debug, Clone)]
pub(crate) struct CliOptions {
    pub(crate) input_url: Option<String>,
    pub(crate) debug_dom: bool,
    pub(crate) debug_style: bool,
    pub(crate) debug_layout: bool,
    pub(crate) allow_workspace_read: bool,
}

impl CliOptions {
    pub(crate) fn from_env() -> Result<Self, CliError> {
        Self::parse_args(env::args().skip(1))
    }

    pub(crate) fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Self, CliError> {
        let mut args = args.into_iter();
        let mut input_url = None;
        let mut debug_dom = env_flag("AURORA_DEBUG_DOM");
        let mut debug_style = env_flag("AURORA_DEBUG_STYLE");
        let mut debug_layout = env_flag("AURORA_DEBUG_LAYOUT");
        let mut allow_workspace_read = env_flag("AURORA_ALLOW_WORKSPACE_READ");

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--fixture" => {
                    let Some(name) = args.next() else {
                        return Err(CliError {
                            message: "Missing fixture name after --fixture".into(),
                            exit_code: 2,
                        });
                    };
                    input_url = Some(fixture_url(&name));
                    allow_workspace_read = true;
                }
                "--allow-workspace-read" => allow_workspace_read = true,
                "--debug-dom" => debug_dom = true,
                "--debug-style" => debug_style = true,
                "--debug-layout" => debug_layout = true,
                other if other.starts_with("--") => {
                    return Err(CliError {
                        message: format!("Unknown flag: {other}"),
                        exit_code: 2,
                    });
                }
                other => {
                    input_url = Some(other.to_string());
                }
            }
        }

        Ok(Self {
            input_url,
            debug_dom,
            debug_style,
            debug_layout,
            allow_workspace_read,
        })
    }
}

pub(crate) fn env_f32(name: &str) -> Option<f32> {
    env::var(name).ok()?.parse::<f32>().ok()
}

fn env_flag(name: &str) -> bool {
    matches!(
        env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}
