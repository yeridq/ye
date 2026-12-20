pub(crate) mod install;

use crate::{Report, cli::Cli, settings};
use anyhow::{Result, ensure};
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};

#[derive(Clone)]
struct Server {
    tool_router: ToolRouter<Self>,
    no_store: bool,
}

fn output(result: Result<Report>) -> Result<String, String> {
    result.map(|r| r.text).map_err(|err| format!("{err:#}"))
}

#[tool_router]
impl Server {
    #[tool(
        description = "Inspect Ye switches, hook status, estimates, stats and automatic updates.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ye_settings(&self) -> Result<String, String> {
        output(settings::show(self.no_store))
    }

    #[tool(
        description = "Recommend ways to save output tokens using local Ye measurements when available. Never changes settings.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn ye_savings(&self) -> Result<String, String> {
        output(settings::advise(self.no_store))
    }

    #[tool(
        description = "Preview a batch of global Ye switches by name or group from ye_settings. Check implied changes and hook installs. Set apply=true only for user-requested changes.",
        annotations(
            read_only_hint = false,
            open_world_hint = false,
            idempotent_hint = true
        )
    )]
    fn ye_switches(
        &self,
        Parameters(change): Parameters<settings::Switches>,
    ) -> Result<String, String> {
        output(change.run())
    }

    #[tool(
        description = "Preview one preference. estimates and default-stats are global. workspace-estimates and stats affect this workspace. auto-update affects this Ye installation. Set apply=true only for an explicit user request.",
        annotations(
            read_only_hint = false,
            open_world_hint = false,
            idempotent_hint = true
        )
    )]
    fn ye_preference(
        &self,
        Parameters(change): Parameters<settings::Preference>,
    ) -> Result<String, String> {
        output(change.run(self.no_store))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Use ye_savings for advice. Preview settings changes before applying. Never enable collection or integrations just to get advice.")
    }
}

pub(crate) fn serve(cli: &Cli) -> Result<Report> {
    ensure!(
        !cli.json && !cli.raw && !cli.detail && !cli.explicit_budget,
        "MCP uses its own output format"
    );
    let server = Server {
        tool_router: Server::tool_router(),
        no_store: cli.no_store,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            server
                .serve(rmcp::transport::stdio())
                .await?
                .waiting()
                .await?;
            Ok::<_, anyhow::Error>(())
        })?;
    Ok(Report {
        passthrough: true,
        ..Report::default()
    })
}
