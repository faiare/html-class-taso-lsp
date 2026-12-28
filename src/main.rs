use std::io;
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    html_class_taso_lsp::tailwind::answer_if_asked();
    html_class_taso_lsp::server::run()
}
