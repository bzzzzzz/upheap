use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "jira_heap_links")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub heap_id: String,
    pub linked_by: String,
    pub epic_key: String,
    pub epic_id: String,
    pub project_id: String,
    pub issue_type: String,
    pub last_pass_at: Option<i64>,
    pub last_error: Option<String>,
    pub priority_map: Option<String>,
    pub time_zone: Option<String>,
    pub unlinked_at: Option<i64>,
    pub polled_at: Option<i64>,
    pub poll_tried_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ActiveModelBehavior for ActiveModel {}
