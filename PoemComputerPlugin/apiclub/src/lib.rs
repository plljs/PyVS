//! Helunox (ai.apiclub.top) importer for Poem. All logic is Rust: the login window, the HTTP calls
//! and the model-profile mapping. `web/index.html` only shows a button and the status.

pub mod import;
pub mod login;
pub mod profiles;
pub mod server;
pub mod state;

pub const SITE: &str = "https://ai.apiclub.top";
pub const LOGIN_URL: &str = "https://ai.apiclub.top/login";
/// OpenAI-compatible endpoint written into the imported profiles.
pub const API_BASE_URL: &str = "https://ai.apiclub.top/v1";
