#[cfg(not(unix))]
fn main() {
    eprintln!("galaxy-code-execve-wrapper is only implemented for UNIX");
    std::process::exit(1);
}

#[cfg(unix)]
pub use galaxy_code_shell_escalation::main_execve_wrapper as main;
