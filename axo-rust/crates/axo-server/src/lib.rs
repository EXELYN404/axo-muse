//! Axo's HTTP surface: the engine, workspace, skills, and browser behind one router.

pub mod embedded;
pub mod research;
pub mod routes;
pub mod state;
pub mod web;

pub use routes::router;
pub use state::AppState;
