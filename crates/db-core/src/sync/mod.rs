//! Pure synchronization plans. Drivers supply fresh catalogs and bounded rows.
//! Only parameterized row plans constructed here are eligible for data writes.
mod rows;
mod schema;
pub use rows::*;
pub use schema::*;

#[cfg(test)]
mod tests;
