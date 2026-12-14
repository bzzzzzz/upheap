use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "jira_outbox")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub item_id: String,
    pub changed_at: i64,
    pub attempts: i32,
    pub moved_out_of: Option<String>,
    pub bulk: bool,
}

impl ActiveModelBehavior for ActiveModel {}
