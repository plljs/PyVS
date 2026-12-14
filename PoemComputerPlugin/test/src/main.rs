//! `poem-test`: MCP stdio server started by the Poem host (it watches the host's requests).

fn main() {
    poem_test::server::run();
}
