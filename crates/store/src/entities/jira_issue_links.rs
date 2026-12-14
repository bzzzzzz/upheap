use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "jira_issue_links")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub item_id: String,
    pub issue_id: String,
    pub issue_key: String,
    pub description_hash: Option<String>,
    pub jira_text_hash: Option<String>,
    pub context_hash: Option<String>,
    pub comments_wait: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ActiveModelBehavior for ActiveModel {}
