use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "document_comments")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub document_id: String,
    pub number: i32,
    pub version_id: String,
    pub block_key: Option<String>,
    pub reply_to: Option<i32>,
    pub body: String,
    pub created_by: String,
    pub created_at: i64,
    pub run_id: Option<String>,
}

impl ActiveModelBehavior for ActiveModel {}
