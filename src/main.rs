mod crypto;
mod model;
mod ssh;
mod storage;
mod tui;
mod vault;

use std::process::ExitCode;

use color_eyre::eyre::Result;

fn main() -> Result<ExitCode> {
    // ssh вызывает этот же бинарник как SSH_ASKPASS: отвечаем до TUI и БД.
    if ssh::is_askpass_mode() {
        return Ok(ssh::askpass_main());
    }

    color_eyre::install()?;
    let ssh_warning = ssh::check_ssh_version();
    let db = storage::Db::open_default()?;
    tui::run(db, ssh_warning)?;
    Ok(ExitCode::SUCCESS)
}
