use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "jira_comment_links")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub comment_id: String,
    pub jira_comment_id: String,
    pub direction: String,
    pub created_at: i64,
}

impl ActiveModelBehavior for ActiveModel {}
