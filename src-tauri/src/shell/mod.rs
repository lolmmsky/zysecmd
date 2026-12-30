pub mod detect;
pub mod integration;

pub use detect::{detect_profiles, find_git_bash_from_git_path, parse_wsl_distros, ShellProfile};
pub use integration::{
    build_launch_spec, classify_shell, detect_clink, materialize_scripts, merge_clink_path,
    IntegrationScripts, LaunchSpec, ShellKind,
};
