use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "item_runs")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub item_id: String,
    pub turn_id: String,
    pub user_id: String,
    pub started_at: i64,
    pub heard_at: i64,
    pub ended_at: Option<i64>,
    pub end_kind: Option<String>,
    pub from_stage: String,
    pub result: Option<String>,
    pub links: Option<String>,
    pub reached: Option<String>,
    pub failure: Option<String>,
    pub cost_micro_usd: Option<i64>,
    pub tool_started_at: Option<i64>,
    pub tool_ended_at: Option<i64>,
    pub agent_tool: Option<String>,
    pub agent_model: Option<String>,
    pub agent_id: Option<String>,
    pub limit_resets_at: Option<i64>,
    pub limit_window: Option<String>,
    pub comments_shown: i32,
    pub review_started_at: Option<i64>,
    pub review_ended_at: Option<i64>,
    pub review_cost_micro_usd: Option<i64>,
    pub review_model: Option<String>,
    pub review_failure: Option<String>,
    pub review_links: Option<String>,
}

impl ActiveModelBehavior for ActiveModel {}
