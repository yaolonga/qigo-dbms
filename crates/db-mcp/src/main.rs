use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use std::io;

// The standalone binary never opens the desktop registry or a database.
struct Disconnected;

impl Executor for Disconnected {
    fn profiles(&mut self) -> &[Profile] {
        &[]
    }

    fn execute(
        &mut self,
        _: &Profile,
        _: Access,
        _: Request,
    ) -> db_core::Result<Response> {
        Err("No driver configured".into())
    }
}

fn main() -> io::Result<()> {
    Server::new(Disconnected, io::stderr().lock()).serve(io::stdin().lock(), io::stdout().lock())
}
