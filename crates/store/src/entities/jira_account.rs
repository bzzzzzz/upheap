use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "jira_account")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub site: String,
    pub status: String,
    pub checked_at: i64,
    pub account_id: Option<String>,
    pub display_name: Option<String>,
    pub message: Option<String>,
}

impl ActiveModelBehavior for ActiveModel {}
