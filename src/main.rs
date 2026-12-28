use std::io;
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    html_class_taso_lsp::server::run()
}
