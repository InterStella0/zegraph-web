use poem::web::Data;
use poem_openapi::OpenApi;

use crate::{or_ise, require, response, AppData};
use crate::api_models::common::*;
use crate::api_models::recaps::*;
use crate::core::utils::*;
use crate::routers::ApiTags;
use crate::workers::recap::{get_server_recap, recap_is_shown, recap_servers};

pub struct RecapApi;

#[OpenApi(tag = "ApiTags::Recaps")]
impl RecapApi {
    /// Servers that have a 2026 recap: those tracked for more than six months. Empty outside the
    /// week the recap is shown, 1 to 7 January 2027 UTC.
    #[oai(path = "/recap/2026/servers", method = "get")]
    async fn get_recap_servers(&self, Data(app): Data<&AppData>) -> Response<Vec<RecapServer>> {
        if !recap_is_shown() {
            return response!(ok vec![]);
        }
        response!(ok or_ise!(recap_servers(app).await, e => "Failed to list recap servers: {}", e))
    }

    /// One server's 2026 recap. Calculated once, then stored. Not found for servers tracked for six
    /// months or less, and outside the week the recap is shown.
    #[oai(path = "/servers/:server_id/recap/2026", method = "get")]
    async fn get_server_recap(
        &self,
        Data(app): Data<&AppData>,
        ServerExtractor(server): ServerExtractor,
        OptionalTokenBearer(user_token): OptionalTokenBearer,
    ) -> Response<ServerRecap> {
        require!(recap_is_shown(), "This recap is not available", ErrorCode::NotFound);
        let servers = or_ise!(recap_servers(app).await, e => "Failed to list recap servers: {}", e);
        require!(
            servers.iter().any(|s| s.server_id == server.server_id),
            "This server has no 2026 recap", ErrorCode::NotFound
        );

        let mut recap = match get_server_recap(app, &server.server_id).await {
            Ok(recap) => recap,
            Err(e) => return handle_worker_result(Err(e), "This server has no 2026 recap"),
        };
        let anonymizer = BriefAnonymizer::new(app, &server.server_id, user_token.map(|t| t.id)).await;
        or_ise!(anonymizer.apply(app, &mut recap.players.rows_mut()).await);
        response!(ok recap)
    }
}
