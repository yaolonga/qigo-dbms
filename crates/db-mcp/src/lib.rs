//! Stdio MCP adapter. Only the trusted host can grant or revoke access.
mod frame;
mod rpc;
use db_core::sql_policy as sql;
mod tools;

use db_core::{Profile, Request, Response};
use serde::Serialize;
use std::{collections::BTreeMap, io::Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    ReadOnly,
    ReadWrite,
}

/// Refresh non-secret snapshots in `profiles` and return an empty slice
/// if the catalog is unavailable. Execute against the
/// supplied snapshot and enforce access in the database as well. Never look
/// up a different endpoint by ID after authorization.
pub trait Executor {
    fn profiles(&mut self) -> &[Profile];

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response>;
}

struct Grant {
    profile: Profile,
    access: Access,
}

fn unique_profile<'a>(profiles: &'a [Profile], id: &str) -> Option<&'a Profile> {
    let mut matches = profiles.iter().filter(|profile| profile.id == id);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub struct Server<E, W> {
    executor: E,
    audit: W,
    grants: BTreeMap<String, Grant>,
    phase: rpc::Phase,
}

impl<E: Executor, W: Write> Server<E, W> {
    /// The allowlist starts empty. Use a dedicated audit sink, never stdout.
    pub fn new(executor: E, audit: W) -> Self {
        Self {
            executor,
            audit,
            grants: BTreeMap::new(),
            phase: rpc::Phase::New,
        }
    }

    /// Capture the exact profile the host approved, not just a reusable ID.
    pub fn grant(&mut self, approved: &Profile, access: Access) -> db_core::Result<()> {
        self.revoke(&approved.id);
        approved.validate()?;
        if !tools::valid_name(&approved.id)
            || unique_profile(self.executor.profiles(), &approved.id) != Some(approved)
        {
            return Err("Unknown, ambiguous or changed profile".into());
        }
        // The MongoDB adapter exposes no writes. Advertise and audit the same
        // effective permission that is passed to the host executor.
        let access = if approved.driver == db_core::Driver::Mongodb {
            Access::ReadOnly
        } else {
            access
        };
        self.grants.insert(
            approved.id.clone(),
            Grant {
                profile: approved.clone(),
                access,
            },
        );
        Ok(())
    }

    /// Call on every edit/delete, including password-only changes which are
    /// deliberately invisible to Profile. Re-grant only after user approval.
    pub fn revoke(&mut self, id: &str) {
        self.grants.remove(id);
    }

    fn refresh_grants(&mut self) {
        let profiles = self.executor.profiles();
        self.grants.retain(|id, grant| {
            unique_profile(profiles, id) == Some(&grant.profile)
        });
    }
}

#[cfg(test)]
mod tests;
