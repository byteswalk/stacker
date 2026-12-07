//! Binds a Git account to one repository by writing that repository's own `.git/config`,
//! so every terminal and agent working there pushes as that account.

pub(crate) mod check;
pub(crate) mod ops;
pub(crate) mod repo;
pub(crate) mod store;
#[cfg(test)]
pub(crate) mod tests;
