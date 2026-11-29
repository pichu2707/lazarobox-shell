//! The user's MCP servers of one chat, started together: what the model may
//! call besides the built-in tools.
//!
//! Trust model, in addition to the one of [`super::client`]:
//!
//! - Nothing here decides whether a call may run. The host calls
//!   [`ExternalSet::call`] only after the user pressed `y` for that exact call
//!   (design D13), and wraps what comes back as untrusted data (D14).
//! - A call is routed by looking the qualified name up in the registry the
//!   model was offered (`Qualified::raw_of`), never by splitting the name. A
//!   name that is not in it reaches no server.
//! - A server that cannot start or list its tools is ONE notice and is left
//!   out; the others keep working. A server runs one request at a time.
//! - [`ExternalSet::shutdown`] stops every server and its process group.

use std::{
    ffi::OsString,
    future::Future,
    path::Path,
    sync::{Arc, OnceLock},
};

use futures::{StreamExt, future::join_all, stream};
use serde_json::Value;
use tokio::{sync::Mutex, time::timeout};

use super::{
    Outcome,
    client::{ClientError, Listed, McpClient, Timeouts},
};
use crate::core::ai::{
    config::{McpApproval, McpServer},
    mcp_catalog::{admits, gsc, is_catalog_server, link, unasked},
    mcp_secrets::{Secrets, redact_list, redact_values},
    sanitize::clean,
    tools::ExternalTool,
    tools::servers::{Qualified, qualify},
};

/// What the model is told when a name reaches no running server.
const NOT_AVAILABLE: &str = "mcp error: that tool is not available";

/// Most servers started at once. The config does not cap the count, and each
/// start spawns a process and waits out a handshake.
const START_AT_ONCE: usize = 8;

/// How long [`ExternalSet::shutdown`] waits for a call in flight to let go of
/// its server; after that the drop of the set kills it.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// Where a turn's set is put once it is started. A turn opens its session (the
/// tool socket, the host's scope) before its servers are up, so the session
/// reads the set from here when a call or a `tools/list` arrives.
pub type Slot = Arc<OnceLock<Arc<ExternalSet>>>;

/// The running servers and the tools they offer.
pub struct ExternalSet {
    /// `None` once stopped.
    clients: Vec<(String, Mutex<Option<McpClient>>)>,
    qualified: Qualified,
    /// The declaration of each server that started: its approval level and
    /// the command that the level's rule compares (design D29, D30).
    servers: Vec<McpServer>,
    /// Why a server is missing, one line each.
    unavailable: Vec<String>,
}

/// Starts one server and reads its tools, or says why it cannot. A `gsc` whose
/// values select the OAuth way is refused first when it has no folder or no
/// token (`stat` only): its server would run a browser flow inside a call. A
/// `google` whose `env` names a credentials folder is refused too.
pub(crate) async fn connect(
    server: &McpServer,
    home: &Path,
    lookup: &impl Fn(&str) -> Option<OsString>,
    redact: &[String],
    timeouts: Timeouts,
) -> Result<(McpClient, Listed), String> {
    let text = |name: &str| lookup(name).map(|v| v.to_string_lossy().into_owned());
    if let Some(why) = gsc::start_refusal(server, home, &text, |token| {
        // A `stat`: an empty file is not a link.
        token.metadata().is_ok_and(|m| m.len() > 0)
    }) {
        return Err(why.to_owned());
    }
    if let Some(why) = link::start_refusal(server) {
        return Err(why.to_owned());
    }
    let mut client =
        McpClient::start_redacting(server, home, lookup, timeouts, redact.to_vec()).await?;
    match client.list_tools_with(|tool| admits(server, tool)).await {
        Ok(tools) => Ok((client, tools)),
        Err(error) => {
            client.shutdown().await;
            Err(redact_values(&error.reason(), redact))
        }
    }
}

/// [`connect`] under the name the chat shows.
async fn start_one(
    server: &McpServer,
    home: &Path,
    lookup: &impl Fn(&str) -> Option<OsString>,
    secrets: &Secrets,
    timeouts: Timeouts,
) -> (String, Result<(McpClient, Listed), String>) {
    // This server's own values only: a value never reaches another server.
    let own = secrets.lookup_for(server, lookup);
    let values = redact_list(server, &own);
    (
        clean(&server.name),
        connect(server, home, &own, &values, timeouts).await,
    )
}

impl ExternalSet {
    /// Starts every server at once, each with lazarobox's environment only
    /// (no `secrets.toml`). Must be called inside a tokio runtime.
    pub async fn start(
        servers: &[&McpServer],
        home: &Path,
        lookup: impl Fn(&str) -> Option<OsString>,
        timeouts: Timeouts,
    ) -> Self {
        Self::start_with(servers, home, lookup, &Secrets::default(), timeouts).await
    }

    /// Starts every server at once. A variable an entry names takes its value
    /// from that server's own table of `secrets`, else from `lookup` (the
    /// host); see [`Secrets::lookup_for`]. Must be called inside a tokio
    /// runtime.
    pub async fn start_with(
        servers: &[&McpServer],
        home: &Path,
        lookup: impl Fn(&str) -> Option<OsString>,
        secrets: &Secrets,
        timeouts: Timeouts,
    ) -> Self {
        // In order, at most `START_AT_ONCE` at a time.
        // The futures are built first: a `StreamExt::map` closure over borrows
        // makes the future fail the `Send` check of a spawned turn.
        let starts: Vec<_> = servers
            .iter()
            .map(|server| start_one(server, home, &lookup, secrets, timeouts))
            .collect();
        let started: Vec<_> = stream::iter(starts).buffered(START_AT_ONCE).collect().await;
        let mut clients = Vec::new();
        let mut kept = Vec::new();
        let mut listed = Vec::new();
        let mut unavailable = Vec::new();
        for (server, (name, result)) in servers.iter().zip(started) {
            match result {
                Ok((client, Listed { tools, .. })) => {
                    listed.push((name.clone(), tools));
                    clients.push((name, Mutex::new(Some(client))));
                    kept.push((*server).clone());
                }
                Err(reason) => unavailable.push(format!("mcp: {name} unavailable: {reason}")),
            }
        }
        let pairs: Vec<(&str, &[_])> = listed
            .iter()
            .map(|(name, tools)| (name.as_str(), tools.as_slice()))
            .collect();
        Self {
            qualified: qualify(&pairs),
            clients,
            servers: kept,
            unavailable,
        }
    }

    /// The level under which the call to `qualified` runs without a `y`, or
    /// `None` when it asks (design D29, D30). Routed as a call is, by the
    /// registry the model was offered, never by splitting the name.
    pub fn unasked_level(&self, qualified: &str) -> Option<McpApproval> {
        let (server, tool) = self.qualified.raw_of(qualified)?;
        let declared = self.servers.iter().find(|s| s.name == server)?;
        unasked(declared, tool).then_some(declared.approval)
    }

    /// The declaration of the server that owns the tool `qualified`, routed
    /// as a call is.
    pub fn declared_for(&self, qualified: &str) -> Option<&McpServer> {
        let (server, _) = self.qualified.raw_of(qualified)?;
        self.servers.iter().find(|s| s.name == server)
    }

    /// The tools offered, under their qualified names.
    pub fn qualified(&self) -> &Qualified {
        &self.qualified
    }

    /// What the chat is told when the servers are up: one `mcp: started <name>`
    /// per server that runs, then the notices.
    pub fn announcements(&self) -> Vec<String> {
        let started = self
            .clients
            .iter()
            .zip(&self.servers)
            .map(|((name, _), server)| {
                let level = match server.approval {
                    McpApproval::Ask => String::new(),
                    level => format!(" \u{b7} approval: {}", level.key()),
                };
                // `reads` runs only the catalog's own server's read tools: any
                // other server would otherwise look as if it ran them unasked.
                let asks = server.approval == McpApproval::Reads && !is_catalog_server(server);
                let note = if asks {
                    ", but every call asks (not the catalog's server)"
                } else {
                    ""
                };
                format!("mcp: started {name}{level}{note}")
            });
        started.chain(self.notices()).collect()
    }

    /// One line per server that is missing and per tool that was dropped.
    pub fn notices(&self) -> Vec<String> {
        let dropped = self.qualified.dropped.iter().map(|d| d.notice());
        self.unavailable.iter().cloned().chain(dropped).collect()
    }

    /// Calls the tool `qualified` with `arguments`. The caller has the user's
    /// approval. Never fails: a name nobody owns, a cancel, a timeout or a
    /// dead server is an error result.
    pub async fn call(
        &self,
        qualified: &str,
        arguments: Value,
        cancel: impl Future<Output = ()>,
    ) -> Outcome {
        let owner = self.qualified.raw_of(qualified).and_then(|(server, raw)| {
            let (_, client) = self.clients.iter().find(|(name, _)| name == server)?;
            Some((client, raw))
        });
        let Some((client, raw)) = owner else {
            return Outcome {
                text: NOT_AVAILABLE.to_owned(),
                is_error: true,
            };
        };
        let mut cancel = std::pin::pin!(cancel);
        // A server answers one request at a time: a second call waits.
        let mut guard = tokio::select! {
            guard = client.lock() => guard,
            () = &mut cancel => {
                return Outcome {
                    text: format!("mcp error: {}", ClientError::Cancelled.reason()),
                    is_error: true,
                };
            }
        };
        match guard.as_mut() {
            Some(client) => client.call(raw, arguments, &mut cancel).await,
            None => Outcome {
                text: NOT_AVAILABLE.to_owned(),
                is_error: true,
            },
        }
    }

    /// A set of just the servers of `keep` that run here: they keep their
    /// processes, moved over; every other server of this set stops. This set
    /// can no longer call anything. A server that cannot be taken in time
    /// (a call still holds it) is left out and said.
    pub async fn narrowed(&self, keep: &[McpServer]) -> Self {
        let mut clients = Vec::new();
        let mut servers = Vec::new();
        let mut unavailable = Vec::new();
        let mut stop = Vec::new();
        for ((name, slot), server) in self.clients.iter().zip(&self.servers) {
            let taken = match timeout(STOP_WAIT, slot.lock()).await {
                Ok(mut guard) => guard.take(),
                Err(_) => None,
            };
            match (keep.contains(server), taken) {
                (true, Some(client)) => {
                    clients.push((name.clone(), Mutex::new(Some(client))));
                    servers.push(server.clone());
                }
                (true, None) => {
                    unavailable.push(format!("mcp: {name} unavailable: it was busy"));
                }
                (false, Some(client)) => stop.push(client),
                (false, None) => {}
            }
        }
        join_all(stop.into_iter().map(McpClient::shutdown)).await;
        let owned: Vec<String> = clients.iter().map(|(name, _)| name.clone()).collect();
        let listed: Vec<(&str, Vec<ExternalTool>)> = owned
            .iter()
            .map(|name| {
                let tools = (self.qualified.tools.iter())
                    .filter(|t| &t.server == name)
                    .map(|t| ExternalTool {
                        name: t.raw.clone(),
                        ..t.tool.clone()
                    })
                    .collect();
                (name.as_str(), tools)
            })
            .collect();
        let pairs: Vec<(&str, &[ExternalTool])> = listed
            .iter()
            .map(|(name, tools)| (*name, tools.as_slice()))
            .collect();
        let mut qualified = qualify(&pairs);
        qualified.dropped = (self.qualified.dropped.iter())
            .filter(|d| {
                owned.contains(&d.server) && d.kept.as_ref().is_none_or(|(s, _)| owned.contains(s))
            })
            .cloned()
            .collect();
        // What failed to start stays failed (it is not retried), but a line
        // about a server that is gone from the list would only confuse.
        let wanted: Vec<String> = keep.iter().map(|s| clean(&s.name)).collect();
        unavailable.extend(
            self.unavailable
                .iter()
                .filter(|line| {
                    wanted
                        .iter()
                        .any(|name| line.starts_with(&format!("mcp: {name} unavailable: ")))
                })
                .cloned(),
        );
        Self {
            clients,
            qualified,
            servers,
            unavailable,
        }
    }

    /// Stops every server and its process group. Works through an `Arc`; a
    /// call after it is refused. A server whose call is still in flight is
    /// waited for at most [`STOP_WAIT`]; one that is missed (or a set that is
    /// just dropped) is killed when it drops, by `Process`'s `Drop` and
    /// `kill_on_drop`.
    pub async fn shutdown(&self) {
        join_all(self.clients.iter().map(|(_, slot)| async {
            let Ok(mut guard) = timeout(STOP_WAIT, slot.lock()).await else {
                return;
            };
            if let Some(client) = guard.take() {
                client.shutdown().await;
            }
        }))
        .await;
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
