use ferncove_review::brand;
use ferncove_review::cli::{self, Command};
use ferncove_review::gui;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match cli::parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "error: {e}\nRun `{} --help` for usage.",
                brand::CLI_BIN
            );
            std::process::exit(2);
        }
    };
    match cmd {
        Command::Gui { state_dir } => {
            if let Err(e) = gui::run_gui(state_dir) {
                eprintln!("error: {e:#}");
                std::process::exit(1);
            }
        }
        other => {
            let code = cli::run_cli(other);
            std::process::exit(code);
        }
    }
}
